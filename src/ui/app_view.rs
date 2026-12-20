use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    div, px, App, AsyncApp, ClipboardItem, Context, Div, FocusHandle, Focusable, KeyDownEvent,
    Rgba, ScrollHandle, SharedString, Subscription, Task, WeakEntity, Window,
};

use crate::config::Config;
use crate::engine::{ConnectionState, EngineCommand, EngineHandle, TelemetrySnapshot};
use crate::log::{LogEntry, Logger, ScopedLogger};
use crate::ui::history_view::{history_csv, render_history_view};
use crate::ui::live_view::{render_live_view, render_monitor_controls, LiveAction, MonitorState};
use crate::ui::logs_view::{render_logs_view, LogFilter, LogsAction};
use crate::ui::outputs_view::{render_outputs_view, OutputsAction, OutputsFormState};
use crate::ui::settings_view::{render_settings_view, SettingsAction, SettingsFormState};
use crate::ui::text_input::TextInputEvent;
use crate::ui::theme::{
    action_button, led_dot, ACCENT_AMBER, ACCENT_CYAN, ACCENT_GREEN, ACCENT_RED, BG_APP,
    BG_ELEVATED, BG_HEADER, BG_HOVER, BORDER, BORDER_STRONG, FONT_SANS, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY,
};

const CONFIG_PATH: &str = "config";
const POLL_INTERVAL: Duration = Duration::from_millis(16);
const NOTICE_TTL: Duration = Duration::from_secs(4);
const COPY_NOTICE_TTL: Duration = Duration::from_secs(2);

fn resign_script_path(executable: Option<&Path>, cwd: Option<&Path>) -> Option<PathBuf> {
    if let Some(resources) = executable.and_then(crate::bundle_resources_dir) {
        let script = resources.join("resign_rekordbox.sh");
        return script.is_file().then_some(script);
    }

    // Standalone launchers can keep the script next to the executable or in
    // the working directory. Avoid embedding the original checkout path.
    [executable.and_then(Path::parent), cwd]
    .into_iter()
    .flatten()
    .map(|dir| dir.join("resign_rekordbox.sh"))
    .find(|script| script.is_absolute() && script.is_file())
}

fn resign_script_command(script: &Path) -> Result<String, String> {
    let path = script
        .to_str()
        .ok_or("The re-sign script path is not valid UTF-8")?;
    // Single quotes preserve spaces, shell expansions and other metacharacters.
    // End the quoted string briefly for each literal apostrophe.
    Ok(format!("bash -- '{}'", path.replace('\'', "'\\''")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppTab {
    Live,
    Outputs,
    Settings,
    Logs,
}

enum PendingConfig {
    Apply {
        tab: AppTab,
        submitted: HashMap<String, String>,
        reload: bool,
    },
    Toggle {
        id: String,
    },
}

pub struct RkbxApp {
    focus_handle: FocusHandle,
    engine: EngineHandle,
    config: Config,
    form_baseline: HashMap<String, String>,
    pending_config: Option<PendingConfig>,
    config_revision: u64,
    active_tab: AppTab,
    snapshot: TelemetrySnapshot,
    log_entries: Vec<LogEntry>,
    log_version: u64,
    log_counts: (usize, usize),
    log_filter: LogFilter,
    outputs_form: OutputsFormState,
    settings_form: SettingsFormState,
    expanded_modules: HashSet<String>,
    has_unsaved_changes: bool,
    outputs_notice: Option<(String, Instant)>,
    settings_notice: Option<(String, Instant)>,
    logs_copied_at: Option<Instant>,
    synced_initial_version: bool,
    data_dir_display: String,
    monitor: MonitorState,
    diagnostics: bool,
    source_menu: bool,
    history_scroll: ScrollHandle,
    outputs_scroll: ScrollHandle,
    settings_scroll: ScrollHandle,
    logs_scroll: ScrollHandle,
    _poll_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for RkbxApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl RkbxApp {
    pub fn new(initial_config: Config, logger: Arc<Logger>, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let engine = EngineHandle::spawn(initial_config.clone(), logger.clone());
        let snapshot = engine.snapshot();
        let log_entries = logger.entries_snapshot();
        let log_version = logger.version();
        let log_counts = logger.counts();

        let outputs_form = OutputsFormState::from_config(&initial_config, cx);
        let settings_form = SettingsFormState::from_config(&initial_config, cx);
        let synced_initial_version = !settings_form.rekordbox_version.is_empty();
        let mut form_baseline = HashMap::new();
        outputs_form.write_into_map(&mut form_baseline, cx);
        settings_form.write_into_map(&mut form_baseline, cx);

        let expanded_modules = HashSet::from([snapshot
            .modules
            .iter()
            .find(|m| m.enabled)
            .map(|m| m.id.clone())
            .unwrap_or_else(|| "osc".into())]);

        let data_dir_display = std::env::current_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| ".".to_string());

        let mut subscriptions = Vec::new();
        for input in outputs_form.all_inputs() {
            subscriptions.push(cx.subscribe(
                &input,
                |this: &mut Self, _input, event: &TextInputEvent, cx| match event {
                    TextInputEvent::Changed(_) => {
                        if !this.has_unsaved_changes {
                            this.has_unsaved_changes = true;
                            cx.notify();
                        }
                    }
                    TextInputEvent::Submit(_) => {
                        this.apply_and_save_all(AppTab::Outputs, cx);
                    }
                },
            ));
        }
        for input in settings_form.all_inputs() {
            subscriptions.push(cx.subscribe(
                &input,
                |this: &mut Self, _input, event: &TextInputEvent, cx| match event {
                    TextInputEvent::Changed(_) => {
                        if !this.has_unsaved_changes {
                            this.has_unsaved_changes = true;
                            cx.notify();
                        }
                    }
                    TextInputEvent::Submit(_) => {
                        this.apply_and_save_all(AppTab::Settings, cx);
                    }
                },
            ));
        }

        let poll_task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cadence = POLL_INTERVAL;
            loop {
                cx.background_executor().timer(cadence).await;
                match this.update(cx, |this, cx| {
                    this.poll_updates(cx);
                    if this.active_tab == AppTab::Live {
                        POLL_INTERVAL
                    } else {
                        Duration::from_millis(50)
                    }
                }) {
                    Ok(next) => cadence = next,
                    Err(_) => break,
                }
            }
        });

        subscriptions.push(cx.on_app_quit(|this, _cx| {
            this.engine.shutdown();
            async {}
        }));

        Self {
            focus_handle,
            engine,
            config: initial_config,
            form_baseline,
            pending_config: None,
            config_revision: 0,
            active_tab: AppTab::Live,
            snapshot,
            log_entries,
            log_version,
            log_counts,
            log_filter: LogFilter::All,
            outputs_form,
            settings_form,
            expanded_modules,
            has_unsaved_changes: false,
            outputs_notice: None,
            settings_notice: None,
            logs_copied_at: None,
            synced_initial_version,
            data_dir_display,
            monitor: MonitorState::load(),
            diagnostics: false,
            source_menu: false,
            history_scroll: ScrollHandle::new(),
            outputs_scroll: ScrollHandle::new(),
            settings_scroll: ScrollHandle::new(),
            logs_scroll: ScrollHandle::new(),
            _poll_task: poll_task,
            _subscriptions: subscriptions,
        }
    }

    fn poll_updates(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;

        let next_snapshot = self.engine.snapshot();
        if let Some(result) = &next_snapshot.config_result {
            if result.revision != self.config_revision {
                self.config_revision = result.revision;
                self.finish_config(result, cx);
                changed = true;
            }
        }
        if next_snapshot.tick_count != self.snapshot.tick_count
            || next_snapshot.running != self.snapshot.running
            || next_snapshot.connection != self.snapshot.connection
            || next_snapshot.checking_updates != self.snapshot.checking_updates
            || next_snapshot.selected_version != self.snapshot.selected_version
            || next_snapshot.available_versions != self.snapshot.available_versions
            || next_snapshot.decks_configured != self.snapshot.decks_configured
            || next_snapshot.master_deck != self.snapshot.master_deck
            || next_snapshot.decks_available != self.snapshot.decks_available
            || next_snapshot.connection_epoch != self.snapshot.connection_epoch
            || next_snapshot.configured_hz != self.snapshot.configured_hz
            || next_snapshot.output_offset_ms != self.snapshot.output_offset_ms
            || next_snapshot.observed_hz != self.snapshot.observed_hz
            || next_snapshot.sample_valid != self.snapshot.sample_valid
            || !Arc::ptr_eq(&next_snapshot.history, &self.snapshot.history)
            || next_snapshot.modules.len() != self.snapshot.modules.len()
            || next_snapshot
                .modules
                .iter()
                .zip(self.snapshot.modules.iter())
                .any(|(a, b)| {
                    a.enabled != b.enabled
                        || a.active != b.active
                        || a.summary != b.summary
                        || a.error != b.error
                        || a.health != b.health
                })
            || next_snapshot.update_status.as_ref().map(|u| &u.message)
                != self.snapshot.update_status.as_ref().map(|u| &u.message)
        {
            if !self.synced_initial_version && !next_snapshot.selected_version.is_empty() {
                self.settings_form.rekordbox_version = next_snapshot.selected_version.clone();
                self.form_baseline.insert(
                    "keeper.rekordbox_version".into(),
                    next_snapshot.selected_version.clone(),
                );
                self.synced_initial_version = true;
            }
            self.monitor.sync(&next_snapshot);
            self.snapshot = next_snapshot;
            changed = true;
        }

        let next_log_ver = self.engine.logger().version();
        if next_log_ver != self.log_version {
            self.log_version = next_log_ver;
            self.log_entries = self.engine.logger().entries_snapshot();
            self.log_counts = self.engine.logger().counts();
            changed = true;
        }

        let now = Instant::now();
        if let Some((message, ts)) = &self.outputs_notice {
            if self.pending_config.is_none()
                && !message.starts_with("Failed")
                && now.duration_since(*ts) >= NOTICE_TTL
            {
                self.outputs_notice = None;
                changed = true;
            }
        }
        if let Some((message, ts)) = &self.settings_notice {
            if self.pending_config.is_none()
                && !message.starts_with("Failed")
                && now.duration_since(*ts) >= NOTICE_TTL
            {
                self.settings_notice = None;
                changed = true;
            }
        }
        if let Some(ts) = self.logs_copied_at {
            if now.duration_since(ts) >= COPY_NOTICE_TTL {
                self.logs_copied_at = None;
                changed = true;
            }
        }

        if changed {
            cx.notify();
        }
    }

    fn on_global_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !event.keystroke.modifiers.secondary(cx) {
            if self.active_tab == AppTab::Live && self.focus_handle.is_focused(_window) {
                let action = match event.keystroke.key.as_str() {
                    "+" | "=" => LiveAction::Zoom(true),
                    "-" => LiveAction::Zoom(false),
                    "f" => LiveAction::Follow,
                    _ => return,
                };
                self.handle_live_action(action, _window, cx);
                cx.stop_propagation();
            }
            return;
        }

        match event.keystroke.key.as_str() {
            "1" => {
                self.active_tab = AppTab::Live;
                self.focus_handle.focus(_window, cx);
                cx.notify();
            }
            "2" => {
                self.active_tab = AppTab::Outputs;
                cx.notify();
            }
            "3" => {
                self.active_tab = AppTab::Settings;
                cx.notify();
            }
            "4" => {
                self.active_tab = AppTab::Logs;
                cx.notify();
            }
            "s" => {
                let tab = if self.active_tab == AppTab::Settings {
                    AppTab::Settings
                } else {
                    AppTab::Outputs
                };
                self.apply_and_save_all(tab, cx);
            }
            "r" => {
                self.engine.send(EngineCommand::Reconnect);
                cx.notify();
            }
            _ => {}
        }
    }

    fn set_module_enabled_in_form(&mut self, id: &str, enabled: bool) {
        match id {
            "link" => self.outputs_form.link_enabled = enabled,
            "osc" => self.outputs_form.osc_enabled = enabled,
            "sacn" => self.outputs_form.sacn_enabled = enabled,
            "file" => self.outputs_form.file_enabled = enabled,
            "setlist" => self.outputs_form.setlist_enabled = enabled,
            _ => {}
        }
    }

    fn form_values(&self, cx: &App) -> HashMap<String, String> {
        let mut values = HashMap::new();
        self.outputs_form.write_into_map(&mut values, cx);
        self.settings_form.write_into_map(&mut values, cx);
        values
    }

    fn config_preview(&self, cx: &App) -> Option<String> {
        if !self.has_unsaved_changes {
            return None;
        }
        let values = self.form_values(cx);
        let changed = |key: &str| values.get(key) != self.form_baseline.get(key);
        let mut impacts = Vec::new();
        if changed("keeper.rekordbox_version") || changed("keeper.decks") {
            impacts.push("reconnect Rekordbox".to_string());
        }
        for module in &self.snapshot.modules {
            if module.active
                && values
                    .keys()
                    .any(|key| key.starts_with(&format!("{}.", module.id)) && changed(key))
            {
                impacts.push(format!("restart {}", module.name));
            }
        }
        if impacts.is_empty() {
            None
        } else {
            Some(format!("Apply will {}.", impacts.join(", ")))
        }
    }

    fn set_config_notice(&mut self, target_tab: AppTab, notice: String) {
        match target_tab {
            AppTab::Outputs => self.outputs_notice = Some((notice, Instant::now())),
            AppTab::Settings => self.settings_notice = Some((notice, Instant::now())),
            _ => {}
        }
    }

    fn apply_and_save_all(&mut self, target_tab: AppTab, cx: &mut Context<Self>) {
        if self.pending_config.is_some() {
            return;
        }
        let submitted = self.form_values(cx);
        let edits: HashMap<_, _> = submitted
            .iter()
            .filter(|(key, value)| self.form_baseline.get(*key) != Some(*value))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        if edits.is_empty() {
            self.has_unsaved_changes = false;
            self.set_config_notice(target_tab, "No changes to apply".into());
            cx.notify();
            return;
        }
        let mut candidate = self.config.entries().clone();
        candidate.extend(edits.clone());
        let cfg = Config::from_map(candidate, ScopedLogger::new(self.engine.logger(), "Config"));
        if let Err(error) = cfg.validate_changes(&self.config) {
            self.set_config_notice(target_tab, format!("Failed validation: {error}"));
            cx.notify();
            return;
        }
        self.pending_config = Some(PendingConfig::Apply {
            tab: target_tab,
            submitted,
            reload: false,
        });
        self.set_config_notice(target_tab, "Applying & saving…".into());
        self.engine.send(EngineCommand::ApplyConfig(edits));
        cx.notify();
    }

    fn finish_config(&mut self, result: &crate::engine::ConfigResult, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_config.take() else {
            return;
        };
        self.config = Config::from_map(
            result.committed.clone(),
            ScopedLogger::new(self.engine.logger(), "Config"),
        );
        match pending {
            PendingConfig::Apply {
                tab,
                submitted,
                reload,
            } => {
                if let Some(error) = &result.error {
                    self.set_config_notice(tab, format!("Failed to apply: {error}"));
                } else if reload {
                    if self.form_values(cx) == submitted {
                        self.outputs_form.sync_from_config(&self.config, cx);
                        self.settings_form.sync_from_config(&self.config, cx);
                        self.form_baseline = self.form_values(cx);
                    } else {
                        // Preserve any draft changes made while the request was running.
                        self.form_baseline = submitted;
                        for (key, value) in self.form_baseline.iter_mut() {
                            if let Some(committed) = self.config.get_raw(key) {
                                *value = committed.to_string();
                            }
                        }
                    }
                    self.set_config_notice(tab, "Reloaded config from disk".into());
                } else {
                    self.form_baseline = submitted;
                    self.set_config_notice(tab, "Applied & saved".into());
                }
            }
            PendingConfig::Toggle { id } => {
                let key = format!("{id}.enabled");
                let enabled = self.config.get_or_default_silent(&key, false);
                self.set_module_enabled_in_form(&id, enabled);
                self.form_baseline.insert(key, enabled.to_string());
                if let Some(error) = &result.error {
                    self.set_config_notice(
                        AppTab::Outputs,
                        format!("Failed to change output: {error}"),
                    );
                } else {
                    self.set_config_notice(AppTab::Outputs, "Output applied & saved".into());
                }
            }
        }
        self.has_unsaved_changes = self.form_values(cx) != self.form_baseline;
    }

    fn discard_unsaved_changes(&mut self, target_tab: AppTab, cx: &mut Context<Self>) {
        if self.pending_config.is_some() {
            return;
        }
        self.outputs_form.sync_from_config(&self.config, cx);
        self.settings_form.sync_from_config(&self.config, cx);
        self.form_baseline = self.form_values(cx);
        self.has_unsaved_changes = false;
        let notice = ("Reverted unsaved edits".to_string(), Instant::now());
        match target_tab {
            AppTab::Outputs => self.outputs_notice = Some(notice),
            AppTab::Settings => self.settings_notice = Some(notice),
            _ => {}
        }
        cx.notify();
    }

    fn toggle_module_live(&mut self, id: String, enabled: bool, cx: &mut Context<Self>) {
        if self.pending_config.is_some() {
            return;
        }
        self.expanded_modules.clear();
        self.expanded_modules.insert(id.clone());
        self.pending_config = Some(PendingConfig::Toggle { id: id.clone() });
        self.set_config_notice(AppTab::Outputs, "Changing output…".into());
        self.engine
            .send(EngineCommand::ToggleModule { id, enabled });
        cx.notify();
    }

    fn handle_live_action(
        &mut self,
        action: LiveAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            LiveAction::OpenSetup => self.active_tab = AppTab::Settings,
            action => {
                if self.monitor.handle(action, &self.snapshot) {
                    if let Err(err) = self.monitor.save() {
                        self.engine.logger().warning(
                            "Monitor",
                            &format!("View preferences were not saved: {err}"),
                        );
                    }
                }
                self.focus_handle.focus(window, cx);
            }
        }
        cx.notify();
    }

    fn handle_outputs_action(
        &mut self,
        action: OutputsAction,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            OutputsAction::ToggleModule { id, enabled } => {
                self.toggle_module_live(id, enabled, cx);
            }
            OutputsAction::ToggleExpand(id) => {
                if !self.expanded_modules.remove(&id) {
                    self.expanded_modules.clear();
                    self.expanded_modules.insert(id);
                }
                cx.notify();
            }
            OutputsAction::SetOscPhraseFormat(fmt) => {
                self.outputs_form.osc_phrase_format = fmt;
                self.has_unsaved_changes = true;
                cx.notify();
            }
            OutputsAction::ToggleOscFlag(flag) => {
                match flag {
                    "autorelease" => {
                        self.outputs_form.osc_trigger_autorelease =
                            !self.outputs_form.osc_trigger_autorelease;
                    }
                    "master/time" => {
                        self.outputs_form.osc_master_time = !self.outputs_form.osc_master_time;
                    }
                    "master/phrase" => {
                        self.outputs_form.osc_master_phrase = !self.outputs_form.osc_master_phrase;
                    }
                    "n/time" => {
                        self.outputs_form.osc_n_time = !self.outputs_form.osc_n_time;
                    }
                    "n/phrase" => {
                        self.outputs_form.osc_n_phrase = !self.outputs_form.osc_n_phrase;
                    }
                    _ => {}
                }
                self.has_unsaved_changes = true;
                cx.notify();
            }
            OutputsAction::SetSacnMode(mode) => {
                self.outputs_form.sacn_mode = mode;
                self.has_unsaved_changes = true;
                cx.notify();
            }
            OutputsAction::ApplyAndSave => {
                self.apply_and_save_all(AppTab::Outputs, cx);
            }
            OutputsAction::Discard => {
                self.discard_unsaved_changes(AppTab::Outputs, cx);
            }
        }
    }

    fn handle_settings_action(
        &mut self,
        action: SettingsAction,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            SettingsAction::SelectVersion(version) => {
                self.settings_form.rekordbox_version = version;
                self.synced_initial_version = true;
                self.has_unsaved_changes = true;
                cx.notify();
            }
            SettingsAction::SelectDecks(decks) => {
                self.settings_form.decks = decks.clamp(1, 4);
                self.has_unsaved_changes = true;
                cx.notify();
            }
            SettingsAction::ToggleKeepWarm => {
                self.settings_form.keep_warm = !self.settings_form.keep_warm;
                self.has_unsaved_changes = true;
                cx.notify();
            }
            SettingsAction::ToggleDebug => {
                self.settings_form.debug = !self.settings_form.debug;
                self.has_unsaved_changes = true;
                cx.notify();
            }
            SettingsAction::ToggleAutoUpdate => {
                self.settings_form.auto_update = !self.settings_form.auto_update;
                self.has_unsaved_changes = true;
                cx.notify();
            }
            SettingsAction::ApplyAndSave => {
                self.apply_and_save_all(AppTab::Settings, cx);
            }
            SettingsAction::Discard => {
                self.discard_unsaved_changes(AppTab::Settings, cx);
            }
            SettingsAction::ReloadFromDisk => {
                if self.pending_config.is_some() {
                    return;
                }
                if let Err(error) = std::fs::read_to_string(CONFIG_PATH) {
                    self.set_config_notice(
                        AppTab::Settings,
                        format!("Failed to read config: {error}"),
                    );
                    cx.notify();
                    return;
                }
                let reloaded = Config::read_from(
                    CONFIG_PATH,
                    ScopedLogger::new(self.engine.logger(), "Config"),
                );
                let entries = reloaded.entries().clone();
                self.pending_config = Some(PendingConfig::Apply {
                    tab: AppTab::Settings,
                    submitted: self.form_values(cx),
                    reload: true,
                });
                self.engine.send(EngineCommand::ApplyConfig(entries));
                self.set_config_notice(AppTab::Settings, "Reloading config…".into());
                cx.notify();
            }
            SettingsAction::Start => self.engine.send(EngineCommand::Start),
            SettingsAction::Stop => self.engine.send(EngineCommand::Stop),
            SettingsAction::Reconnect => self.engine.send(EngineCommand::Reconnect),
            SettingsAction::CheckUpdates => {
                self.engine.send(EngineCommand::CheckUpdates);
                cx.notify();
            }
            SettingsAction::CopyResignCommand => {
                let executable = std::env::current_exe().ok();
                let cwd = std::env::current_dir().ok();
                let command = resign_script_path(executable.as_deref(), cwd.as_deref())
                    .ok_or_else(|| {
                        "Re-sign script is unavailable; check the installation".to_string()
                    })
                    .and_then(|script| resign_script_command(&script));
                match command {
                    Ok(command) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(command));
                        self.set_config_notice(
                            AppTab::Settings,
                            "Copied re-sign command to clipboard".into(),
                        );
                    }
                    Err(error) => self.set_config_notice(
                        AppTab::Settings,
                        format!("Failed to copy command: {error}"),
                    ),
                }
                cx.notify();
            }
        }
    }

    fn handle_logs_action(
        &mut self,
        action: LogsAction,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            LogsAction::SetFilter(filter) => {
                self.log_filter = filter;
                cx.notify();
            }
            LogsAction::CopyLogs => {
                let text = self
                    .log_entries
                    .iter()
                    .filter(|e| self.log_filter.matches(e.level))
                    .map(|e| {
                        format!(
                            "{} [{:?}] [{}] {}",
                            e.timestamp, e.level, e.source, e.message
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.logs_copied_at = Some(Instant::now());
                cx.notify();
            }
            LogsAction::ClearLogs => {
                self.engine.logger().clear();
                self.log_entries.clear();
                self.log_counts = (0, 0);
                self.log_version = self.engine.logger().version();
                cx.notify();
            }
        }
    }

    fn connection_badge(&self, compact: bool) -> (SharedString, Rgba) {
        match &self.snapshot.connection {
            ConnectionState::Connected { version } => {
                let prefix = if compact { "RB" } else { "Rekordbox" };
                let state = if self.snapshot.sample_valid {
                    ""
                } else {
                    " · Awaiting data"
                };
                (
                    format!("{prefix} {version}{state}").into(),
                    if self.snapshot.sample_valid {
                        ACCENT_GREEN
                    } else {
                        ACCENT_AMBER
                    },
                )
            }
            ConnectionState::Searching => ("Searching".into(), ACCENT_AMBER),
            ConnectionState::Stopped => ("Stopped".into(), TEXT_MUTED),
            ConnectionState::Error { .. } => ("Source fault".into(), ACCENT_RED),
        }
    }

    fn render_tab_button(
        &self,
        id: &'static str,
        label: &'static str,
        tab: AppTab,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let active = self.active_tab == tab;
        div()
            .id(id)
            .h(px(24.))
            .px(px(9.))
            .flex()
            .items_center()
            .justify_center()
            .bg(if active { BORDER_STRONG } else { BG_ELEVATED })
            .border_1()
            .border_color(if active { ACCENT_CYAN } else { BORDER })
            .text_size(px(11.))
            .text_color(if active { TEXT_PRIMARY } else { TEXT_SECONDARY })
            .cursor_pointer()
            .whitespace_nowrap()
            .hover(|s| s.bg(BG_HOVER))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.active_tab = tab;
                this.source_menu = false;
                this.focus_handle.focus(window, cx);
                cx.notify();
            }))
            .child(label)
    }

    fn render_header(&self, window: &Window, cx: &Context<Self>) -> Div {
        let compact = window.viewport_size().width < px(880.);
        let (source, color) = self.connection_badge(compact);
        let weak = cx.entity().downgrade();
        let on_action: Rc<dyn Fn(LiveAction, &mut Window, &mut App)> =
            Rc::new(move |action, window, cx| {
                let _ = weak.update(cx, |this, cx| this.handle_live_action(action, window, cx));
            });
        let controls = self.active_tab == AppTab::Live;
        let buttons = div()
            .flex()
            .gap(px(3.))
            .child(self.render_tab_button("tab-live", "Monitor", AppTab::Live, cx))
            .child(self.render_tab_button("tab-outputs", "Patch", AppTab::Outputs, cx))
            .child(self.render_tab_button("tab-logs", "History", AppTab::Logs, cx));
        let source_control = div()
            .id("source-status")
            .h(px(24.))
            .px(px(5.))
            .flex()
            .items_center()
            .gap(px(5.))
            .cursor_pointer()
            .min_w_0()
            .text_size(px(11.))
            .text_color(TEXT_PRIMARY)
            .hover(|s| s.bg(BG_HOVER))
            .on_click(cx.listener(|this, _, _, cx| {
                this.source_menu = !this.source_menu;
                cx.notify();
            }))
            .child(led_dot(color, 7.))
            .child(div().truncate().child(source))
            .child(div().text_color(TEXT_MUTED).child("⌄"));
        let mut bar = div()
            .h(px(34.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .flex_shrink_0()
            .child(buttons)
            .child(div().h(px(22.)).w(px(1.)).bg(BORDER))
            .child(source_control)
            .child(div().flex_1());
        if controls && !compact {
            bar = bar.child(render_monitor_controls(
                &self.monitor,
                &self.snapshot,
                false,
                on_action.clone(),
            ));
        }
        bar = bar.child(self.render_tab_button("tab-settings", "Setup", AppTab::Settings, cx));
        let mut header = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .bg(BG_HEADER)
            .border_b_1()
            .border_color(BORDER)
            .child(bar);
        if controls && compact {
            header = header.child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .h(px(30.))
                    .px(px(8.))
                    .border_t_1()
                    .border_color(BORDER)
                    .child(render_monitor_controls(
                        &self.monitor,
                        &self.snapshot,
                        true,
                        on_action,
                    )),
            );
        }
        if self.source_menu {
            let running = self.snapshot.running;
            header = header.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(30.))
                    .px(px(8.))
                    .gap(px(8.))
                    .border_t_1()
                    .border_color(BORDER)
                    .child(
                        action_button("source-reconnect", "Reconnect", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.engine.send(EngineCommand::Reconnect);
                                this.source_menu = false;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        action_button(
                            "source-start-stop",
                            if running { "Stop" } else { "Start" },
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.engine.send(if running {
                                EngineCommand::Stop
                            } else {
                                EngineCommand::Start
                            });
                            this.source_menu = false;
                            cx.notify();
                        })),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(TEXT_MUTED)
                            .child("Attachment and timing settings in Setup"),
                    ),
            );
        }
        header
    }

    fn render_status_bar(&self, cx: &Context<Self>) -> Div {
        let active = self.snapshot.modules.iter().filter(|m| m.active).count();
        let enabled = self.snapshot.modules.iter().filter(|m| m.enabled).count();
        let fault = self
            .snapshot
            .modules
            .iter()
            .filter(|m| m.error.is_some())
            .count();
        let (_, source_color) = self.connection_badge(true);
        let output_color = if fault > 0 {
            ACCENT_RED
        } else if active > 0 {
            ACCENT_GREEN
        } else {
            TEXT_MUTED
        };
        let master = self
            .snapshot
            .master_deck
            .and_then(|i| self.snapshot.decks.iter().find(|d| d.index == i));
        let master_label = master
            .map(|d| {
                d.measured_bpm
                    .filter(|_| {
                        d.sample_at
                            .is_some_and(|t| t.elapsed() <= Duration::from_millis(300))
                    })
                    .map(|b| format!("D{} · {b:.2} BPM", d.index + 1))
                    .unwrap_or_else(|| format!("D{} · — BPM", d.index + 1))
            })
            .unwrap_or_else(|| "No master".into());
        let rate = if self.snapshot.observed_hz > 0.0 {
            format!(
                "{:.0}/{} Hz",
                self.snapshot.observed_hz, self.snapshot.configured_hz
            )
        } else {
            format!("—/{} Hz", self.snapshot.configured_hz)
        };
        div()
            .h(px(27.))
            .px(px(8.))
            .flex_shrink_0()
            .bg(BG_HEADER)
            .border_t_1()
            .border_color(BORDER)
            .text_size(px(11.))
            .text_color(TEXT_SECONDARY)
            .flex()
            .items_center()
            .gap(px(12.))
            .child(led_dot(source_color, 6.))
            .child(master_label)
            .child(div().h(px(15.)).w(px(1.)).bg(BORDER))
            .child(
                div()
                    .id("status-outputs-jump")
                    .cursor_pointer()
                    .text_color(output_color)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.active_tab = AppTab::Outputs;
                        cx.notify();
                    }))
                    .child(if fault > 0 {
                        format!("{active}/{enabled} initialized · {fault} fault")
                    } else {
                        format!("{active}/{enabled} initialized")
                    }),
            )
            .child(div().flex_1())
            .child(format!("Offset {:+.1} ms", self.snapshot.output_offset_ms))
            .child(format!(
                "Decks {}/{}",
                self.snapshot.decks_available, self.snapshot.decks_configured
            ))
            .child(format!("Tracking {rate}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resign_command_quotes_bundle_paths_for_the_shell() {
        let script = Path::new(
            "/Applications/Operator's $apps/Phasepatch.app/Contents/Resources/resign_rekordbox.sh",
        );
        assert_eq!(resign_script_command(script).unwrap(), "bash -- '/Applications/Operator'\\''s $apps/Phasepatch.app/Contents/Resources/resign_rekordbox.sh'");
    }
}

impl Render for RkbxApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if window.focused(cx).is_none() {
            self.focus_handle.focus(window, cx);
        }
        let weak = cx.entity().downgrade();

        let body: gpui::AnyElement = match self.active_tab {
            AppTab::Live => {
                let weak_cb = weak.clone();
                let on_action: Rc<dyn Fn(LiveAction, &mut Window, &mut App)> =
                    Rc::new(move |action, window, cx| {
                        let _ = weak_cb.update(cx, |this, cx| {
                            this.handle_live_action(action, window, cx);
                        });
                    });
                render_live_view(&self.snapshot, &self.monitor, window, on_action)
                    .into_any_element()
            }
            AppTab::Outputs => {
                let weak_cb = weak.clone();
                let on_action: Rc<dyn Fn(OutputsAction, &mut Window, &mut App)> =
                    Rc::new(move |action, window, cx| {
                        let _ = weak_cb.update(cx, |this, cx| {
                            this.handle_outputs_action(action, window, cx);
                        });
                    });
                let preview = self.config_preview(cx);
                let notice = self
                    .outputs_notice
                    .as_ref()
                    .map(|(s, _)| s.as_str())
                    .or(preview.as_deref());
                render_outputs_view(
                    &self.outputs_form,
                    &self.snapshot,
                    &self.expanded_modules,
                    self.has_unsaved_changes,
                    &self.outputs_scroll,
                    notice,
                    on_action,
                )
                .into_any_element()
            }
            AppTab::Settings => {
                let weak_cb = weak.clone();
                let on_action: Rc<dyn Fn(SettingsAction, &mut Window, &mut App)> =
                    Rc::new(move |action, window, cx| {
                        let _ = weak_cb.update(cx, |this, cx| {
                            this.handle_settings_action(action, window, cx);
                        });
                    });
                let preview = self.config_preview(cx);
                let notice = self
                    .settings_notice
                    .as_ref()
                    .map(|(s, _)| s.as_str())
                    .or(preview.as_deref());
                render_settings_view(
                    &self.settings_form,
                    &self.snapshot,
                    self.has_unsaved_changes,
                    &self.data_dir_display,
                    &self.settings_scroll,
                    notice,
                    on_action,
                )
                .into_any_element()
            }
            AppTab::Logs => {
                let weak_cb = weak.clone();
                let on_action: Rc<dyn Fn(LogsAction, &mut Window, &mut App)> =
                    Rc::new(move |action, window, cx| {
                        let _ = weak_cb
                            .update(cx, |this, cx| this.handle_logs_action(action, window, cx));
                    });
                let subnav = div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(32.))
                    .px(px(8.))
                    .bg(BG_HEADER)
                    .child(
                        action_button(
                            "history-observed",
                            "Observed master tracks",
                            !self.diagnostics,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.diagnostics = false;
                            cx.notify();
                        })),
                    )
                    .child(
                        action_button("history-diagnostics", "Diagnostics", self.diagnostics)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.diagnostics = true;
                                cx.notify();
                            })),
                    );
                let content = if self.diagnostics {
                    render_logs_view(
                        &self.log_entries,
                        self.log_filter,
                        &self.logs_scroll,
                        self.logs_copied_at.is_some(),
                        on_action,
                    )
                    .into_any_element()
                } else {
                    let history = Arc::clone(&self.snapshot.history);
                    render_history_view(&self.snapshot, &self.history_scroll, move |_, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(history_csv(&history)));
                    })
                    .into_any_element()
                };
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(subnav)
                    .child(div().flex_1().min_h(px(0.)).child(content))
                    .into_any_element()
            }
        };

        div()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_global_key_down))
            .flex()
            .flex_col()
            .size_full()
            .bg(BG_APP)
            .text_color(TEXT_PRIMARY)
            .font_family(FONT_SANS)
            .text_size(px(12.))
            .child(self.render_header(window, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .child(body),
            )
            .child(self.render_status_bar(cx))
    }
}

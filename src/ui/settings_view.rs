use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    div, px, App, Context, Div, ElementId, Entity, FontWeight, Rgba, ScrollHandle, SharedString,
    Window,
};

use crate::config::Config;
use crate::engine::{ConnectionState, TelemetrySnapshot, UpdateCheckResult};

use super::text_input::TextInput;
use super::theme::{
    action_button, action_button_with_hint, led_dot, section_label, status_pill, toggle_switch,
    ACCENT_AMBER, ACCENT_AMBER_DIM, ACCENT_CYAN, ACCENT_CYAN_DIM, ACCENT_GREEN, ACCENT_GREEN_DIM,
    ACCENT_RED, BG_APP, BG_ELEVATED, BG_HEADER, BG_HOVER, BG_SURFACE, BORDER, BORDER_STRONG,
    FONT_MONO, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};

pub struct SettingsFormState {
    pub rekordbox_version: String,
    pub decks: usize,
    pub update_rate: Entity<TextInput>,
    pub slow_update_every_nth: Entity<TextInput>,
    pub delay_compensation: Entity<TextInput>,
    pub keep_warm: bool,
    pub debug: bool,
    pub auto_update: bool,
}

fn raw_or<'a>(config: &'a Config, key: &str, default: &'a str) -> &'a str {
    config.get_raw(key).unwrap_or(default)
}

fn normalize_decks(raw: usize) -> usize {
    raw.clamp(1, 4)
}

impl SettingsFormState {
    pub fn from_config<T: 'static>(config: &Config, cx: &mut Context<T>) -> Self {
        let make_input = |cx: &mut Context<T>, key: &str, default: &str, placeholder: &str| {
            let val = raw_or(config, key, default).to_string();
            let placeholder = placeholder.to_string();
            cx.new(|cx| TextInput::new(cx, val, placeholder).monospace())
        };

        Self {
            rekordbox_version: raw_or(config, "keeper.rekordbox_version", "")
                .trim()
                .to_string(),
            decks: normalize_decks(config.get_or_default_silent("keeper.decks", 2usize)),
            update_rate: make_input(cx, "keeper.update_rate", "50", "50"),
            slow_update_every_nth: make_input(cx, "keeper.slow_update_every_nth", "50", "50"),
            delay_compensation: make_input(cx, "keeper.delay_compensation", "0", "0"),
            keep_warm: config.get_or_default_silent("keeper.keep_warm", true),
            debug: config.get_or_default_silent("app.debug", false),
            auto_update: config.get_or_default_silent("app.auto_update", false),
        }
    }

    /// Returns all text input entities so the parent view can subscribe to Changed/Submit events.
    pub fn all_inputs(&self) -> Vec<Entity<TextInput>> {
        vec![
            self.update_rate.clone(),
            self.slow_update_every_nth.clone(),
            self.delay_compensation.clone(),
        ]
    }

    pub fn sync_from_config(&mut self, config: &Config, cx: &mut App) {
        let sync_input = |entity: &Entity<TextInput>, key: &str, default: &str, cx: &mut App| {
            let val = raw_or(config, key, default).to_string();
            entity.update(cx, |input, cx| input.set_value(val, cx));
        };

        self.rekordbox_version = raw_or(config, "keeper.rekordbox_version", "")
            .trim()
            .to_string();
        self.decks = normalize_decks(config.get_or_default_silent("keeper.decks", 2usize));
        sync_input(&self.update_rate, "keeper.update_rate", "50", cx);
        sync_input(
            &self.slow_update_every_nth,
            "keeper.slow_update_every_nth",
            "50",
            cx,
        );
        sync_input(
            &self.delay_compensation,
            "keeper.delay_compensation",
            "0",
            cx,
        );
        self.keep_warm = config.get_or_default_silent("keeper.keep_warm", true);
        self.debug = config.get_or_default_silent("app.debug", false);
        self.auto_update = config.get_or_default_silent("app.auto_update", false);
    }

    pub fn write_into_map(&self, out: &mut HashMap<String, String>, cx: &App) {
        out.insert(
            "keeper.rekordbox_version".to_string(),
            self.rekordbox_version.trim().to_string(),
        );
        out.insert("keeper.decks".to_string(), self.decks.to_string());
        put_input(out, "keeper.update_rate", &self.update_rate, cx);
        put_input(
            out,
            "keeper.slow_update_every_nth",
            &self.slow_update_every_nth,
            cx,
        );
        put_input(
            out,
            "keeper.delay_compensation",
            &self.delay_compensation,
            cx,
        );
        out.insert("keeper.keep_warm".to_string(), self.keep_warm.to_string());
        out.insert("app.debug".to_string(), self.debug.to_string());
        out.insert("app.auto_update".to_string(), self.auto_update.to_string());
    }
}

fn put_input(out: &mut HashMap<String, String>, key: &str, entity: &Entity<TextInput>, cx: &App) {
    out.insert(key.to_string(), entity.read(cx).value().trim().to_string());
}

pub enum SettingsAction {
    SelectVersion(String),
    SelectDecks(usize),
    ToggleKeepWarm,
    ToggleDebug,
    ToggleAutoUpdate,
    ApplyAndSave,
    Discard,
    ReloadFromDisk,
    CheckUpdates,
    CopyResignCommand,
    Start,
    Stop,
    Reconnect,
}

pub fn render_settings_view(
    form: &SettingsFormState,
    snapshot: &TelemetrySnapshot,
    has_unsaved_changes: bool,
    data_dir_display: &str,
    scroll_handle: &ScrollHandle,
    status_notice: Option<&str>,
    on_action: Rc<dyn Fn(SettingsAction, &mut Window, &mut App)>,
) -> Div {
    let discard_cb = Rc::clone(&on_action);
    let reload_cb = Rc::clone(&on_action);
    let apply_cb = Rc::clone(&on_action);

    let status_badge = if has_unsaved_changes {
        Some(status_pill(
            "Unsaved changes",
            ACCENT_AMBER,
            ACCENT_AMBER_DIM,
        ))
    } else {
        None
    };

    let top_bar = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .px(px(16.))
        .py(px(10.))
        .bg(BG_HEADER)
        .border_b_1()
        .border_color(BORDER)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.))
                .min_w_0()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .text_color(TEXT_PRIMARY)
                        .whitespace_nowrap()
                        .child("Setup"),
                )
                .when_some(status_badge, |el, badge| el.child(badge)),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .flex_shrink_0()
                .when(has_unsaved_changes, |el| {
                    el.child(
                        action_button("settings-discard", "Discard", false).on_click(
                            move |_, window, cx| {
                                discard_cb(SettingsAction::Discard, window, cx);
                            },
                        ),
                    )
                })
                .child(
                    action_button("settings-reload-config", "Reload", false).on_click(
                        move |_, window, cx| {
                            reload_cb(SettingsAction::ReloadFromDisk, window, cx);
                        },
                    ),
                )
                .child(
                    action_button_with_hint("settings-apply-save", "Apply & Save", "⌘S", true)
                        .on_click(move |_, window, cx| {
                            apply_cb(SettingsAction::ApplyAndSave, window, cx);
                        }),
                ),
        );

    let target_section = render_target_section(form, snapshot, Rc::clone(&on_action));
    let keeper_section = render_keeper_section(form, snapshot, Rc::clone(&on_action));
    let app_updates_section = render_app_updates_section(form, snapshot, Rc::clone(&on_action));
    let environment_section = render_environment_section(data_dir_display, on_action);

    div()
        .flex()
        .flex_col()
        .flex_1()
        .h_full()
        .min_w_0()
        .bg(BG_APP)
        .child(top_bar)
        .when_some(status_notice, |el, notice| {
            let color = if notice.starts_with("Failed") {
                ACCENT_RED
            } else {
                TEXT_SECONDARY
            };
            el.child(
                div()
                    .px(px(16.))
                    .py(px(6.))
                    .text_xs()
                    .text_color(color)
                    .child(notice.to_string()),
            )
        })
        .child(
            div()
                .id("settings-scroll")
                .flex_1()
                .overflow_y_scroll()
                .track_scroll(scroll_handle)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .p(px(14.))
                        .gap(px(12.))
                        .child(target_section)
                        .child(keeper_section)
                        .child(app_updates_section)
                        .child(environment_section),
                ),
        )
}

fn render_target_section(
    form: &SettingsFormState,
    snapshot: &TelemetrySnapshot,
    on_action: Rc<dyn Fn(SettingsAction, &mut Window, &mut App)>,
) -> Div {
    let version_picker = if snapshot.available_versions.is_empty() {
        div()
            .text_size(px(11.))
            .text_color(TEXT_MUTED)
            .child("No embedded Rekordbox profiles loaded. Check Diagnostics for details.")
    } else {
        let configured_missing = !form.rekordbox_version.is_empty()
            && !snapshot
                .available_versions
                .iter()
                .any(|v| v == &form.rekordbox_version);

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div().flex().flex_row().flex_wrap().gap(px(6.)).children(
                    snapshot
                        .available_versions
                        .iter()
                        .enumerate()
                        .map(|(idx, ver)| {
                            let selected = ver == &form.rekordbox_version;
                            let ver_owned = ver.clone();
                            let cb = Rc::clone(&on_action);

                            div()
                                .id(SharedString::from(format!("settings-ver-{idx}-{ver}")))
                                .flex()
                                .items_center()
                                .justify_center()
                                .px(px(10.))
                                .py(px(5.))
                                .rounded(px(6.))
                                .border_1()
                                .cursor_pointer()
                                .text_xs()
                                .font_family(FONT_MONO)
                                .font_weight(FontWeight::SEMIBOLD)
                                .whitespace_nowrap()
                                .when(selected, |el| {
                                    el.bg(ACCENT_CYAN_DIM)
                                        .border_color(ACCENT_CYAN)
                                        .text_color(ACCENT_CYAN)
                                })
                                .when(!selected, |el| {
                                    el.bg(BG_ELEVATED)
                                        .border_color(BORDER)
                                        .text_color(TEXT_SECONDARY)
                                        .hover(|s| {
                                            s.bg(BG_HOVER)
                                                .border_color(BORDER_STRONG)
                                                .text_color(TEXT_PRIMARY)
                                        })
                                })
                                .on_click(move |_, window, cx| {
                                    cb(
                                        SettingsAction::SelectVersion(ver_owned.clone()),
                                        window,
                                        cx,
                                    );
                                })
                                .child(ver.clone())
                        }),
                ),
            )
            .when(configured_missing, |el| {
                el.child(
                    div()
                        .text_size(px(11.))
                        .font_family(FONT_MONO)
                        .text_color(ACCENT_AMBER)
                        .child(format!(
                            "Configured version '{}' is not present in this Phasepatch build.",
                            form.rekordbox_version
                        )),
                )
            })
    };

    let deck_action = Rc::clone(&on_action);
    let deck_selector = div()
        .flex()
        .flex_row()
        .items_center()
        .w(px(220.))
        .h(px(30.))
        .p(px(2.))
        .gap(px(2.))
        .rounded(px(6.))
        .bg(BG_ELEVATED)
        .border_1()
        .border_color(BORDER)
        .children(
            [
                ("settings-decks-1", "1"),
                ("settings-decks-2", "2"),
                ("settings-decks-3", "3"),
                ("settings-decks-4", "4"),
            ]
            .into_iter()
            .enumerate()
            .map(|(index, (id, label))| {
                let cb = Rc::clone(&deck_action);
                let count = index + 1;
                deck_segment_button(id, label, form.decks == count, move |window, cx| {
                    cb(SettingsAction::SelectDecks(count), window, cx)
                })
            }),
        );

    let (source_text, source_color) = match &snapshot.connection {
        ConnectionState::Stopped => ("Stopped".to_string(), TEXT_MUTED),
        ConnectionState::Searching => ("Searching for Rekordbox…".to_string(), ACCENT_AMBER),
        ConnectionState::Connected { version } => (
            format!(
                "Attached · profile {version} · build {}",
                snapshot.source_build.as_deref().unwrap_or("unknown")
            ),
            if snapshot.sample_valid {
                ACCENT_GREEN
            } else {
                ACCENT_AMBER
            },
        ),
        ConnectionState::Error { message, hint } => (
            format!(
                "{}{}",
                message,
                hint.as_ref()
                    .map(|hint| format!(". {hint}"))
                    .unwrap_or_default()
            ),
            ACCENT_RED,
        ),
    };
    let active = snapshot.running;
    let run_cb = Rc::clone(&on_action);
    let reconnect_cb = on_action;
    let source_control = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(led_dot(source_color, 7.))
                .child(div().text_xs().text_color(source_color).child(source_text)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .flex_shrink_0()
                .child(
                    action_button(
                        "source-start-stop",
                        if active { "Stop" } else { "Start" },
                        !active,
                    )
                    .on_click(move |_, window, cx| {
                        run_cb(
                            if active {
                                SettingsAction::Stop
                            } else {
                                SettingsAction::Start
                            },
                            window,
                            cx,
                        )
                    }),
                )
                .child(
                    action_button_with_hint("source-reconnect", "Reconnect", "⌘R", false).on_click(
                        move |_, window, cx| reconnect_cb(SettingsAction::Reconnect, window, cx),
                    ),
                ),
        );

    faceplate_shell()
        .child(
            faceplate_header("REKORDBOX TARGET").child(
                div()
                    .text_size(px(11.))
                    .font_family(FONT_MONO)
                    .text_color(TEXT_MUTED)
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child("Built-in profiles"),
            ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .px(px(14.))
                .py(px(12.))
                .child(source_control)
                .child(inline_caption(format!("{} configured · {} available · {}", snapshot.decks_configured, snapshot.decks_available, if snapshot.sample_valid { "Valid source samples" } else { "Waiting for valid source samples" })))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(field_label("Rekordbox Version"))
                        .child(version_picker),
                )
                .when(form.rekordbox_version == "7.2.20", |el| {
                    el.child(inline_caption("Apple Silicon build 7.2.20.0354, decks 1–2 validated. Decks 3–4 offsets are inferred."))
                })
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .pt(px(10.))
                        .border_t_1()
                        .border_color(BORDER)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .min_w_0()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(TEXT_PRIMARY)
                                        .child("Active Deck Count"),
                                )
                                .child(inline_caption(
                                    "Match your Rekordbox performance deck layout.",
                                )),
                        )
                        .child(deck_selector),
                ),
        )
}

fn render_keeper_section(
    form: &SettingsFormState,
    snapshot: &TelemetrySnapshot,
    on_action: Rc<dyn Fn(SettingsAction, &mut Window, &mut App)>,
) -> Div {
    let keep_warm_cb = on_action;

    faceplate_shell()
        .child(faceplate_header("BEATKEEPER TIMING"))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .px(px(14.))
                .py(px(12.))
                .child(three_col_row(
                    field_row("Update Rate (Hz)", &form.update_rate),
                    field_row("Slow Update (every Nth)", &form.slow_update_every_nth),
                    field_row("Delay Compensation (ms)", &form.delay_compensation),
                ))
                .child(inline_caption(
                    "Positive advances output timing; negative delays it.",
                ))
                .child(
                    div()
                        .text_size(px(11.))
                        .font_family(FONT_MONO)
                        .text_color(TEXT_SECONDARY)
                        .child(format!(
                            "{} Hz configured · {} observed · tick p50/p95/p99 {} · {} missed intervals",
                            snapshot.configured_hz,
                            if snapshot.observed_hz > 0. {
                                format!("{:.1} Hz", snapshot.observed_hz)
                            } else {
                                "—".into()
                            },
                            if snapshot.tick_p95_ms > 0. {
                                format!("{:.2}/{:.2}/{:.2} ms", snapshot.tick_p50_ms, snapshot.tick_p95_ms, snapshot.tick_p99_ms)
                            } else {
                                "—".into()
                            },
                            snapshot.missed_intervals,
                        )),
                )
                .child(toggle_row(
                    "toggle-keep-warm",
                    "Keep Non-Master Decks Warm",
                    "Continuously tracks background decks for smoother transitions between decks.",
                    form.keep_warm,
                    true,
                    move |window, cx| {
                        keep_warm_cb(SettingsAction::ToggleKeepWarm, window, cx);
                    },
                )),
        )
}

fn render_app_updates_section(
    form: &SettingsFormState,
    snapshot: &TelemetrySnapshot,
    on_action: Rc<dyn Fn(SettingsAction, &mut Window, &mut App)>,
) -> Div {
    let debug_cb = Rc::clone(&on_action);
    let auto_update_cb = Rc::clone(&on_action);
    let check_cb = on_action;

    faceplate_shell()
        .child(faceplate_header("APPLICATION UPDATES"))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .px(px(14.))
                .py(px(12.))
                .child(toggle_row(
                    "toggle-debug",
                    "Debug Logging",
                    "Emit verbose diagnostic entries in the live log view.",
                    form.debug,
                    false,
                    move |window, cx| {
                        debug_cb(SettingsAction::ToggleDebug, window, cx);
                    },
                ))
                .child(toggle_row(
                    "toggle-auto-update",
                    "Check on Startup",
                    "Automatically check Phasepatch app releases.",
                    form.auto_update,
                    true,
                    move |window, cx| {
                        auto_update_cb(SettingsAction::ToggleAutoUpdate, window, cx);
                    },
                ))
                .child(div().flex().flex_row().items_center().child(
                    action_button("settings-check-updates", "Check App Releases", false).on_click(
                        move |_, window, cx| {
                            check_cb(SettingsAction::CheckUpdates, window, cx);
                        },
                    ),
                )),
        )
        .when_some(
            render_update_status_strip(snapshot.checking_updates, snapshot.update_status.as_ref()),
            |el, strip| el.child(strip),
        )
}

fn render_update_status_strip(
    checking_updates: bool,
    update_status: Option<&UpdateCheckResult>,
) -> Option<Div> {
    if checking_updates {
        return Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .px(px(14.))
                .py(px(9.))
                .border_t_1()
                .border_color(ACCENT_CYAN.alpha(0.35))
                .bg(ACCENT_CYAN_DIM)
                .child(led_dot(ACCENT_CYAN, 6.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(ACCENT_CYAN)
                        .child("Checking for updates..."),
                ),
        );
    }

    let status = update_status?;
    let all_current = status.exe_up_to_date;
    let (accent, bg) = if all_current {
        (ACCENT_GREEN, ACCENT_GREEN_DIM)
    } else {
        (ACCENT_AMBER, ACCENT_AMBER_DIM)
    };

    Some(
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .px(px(14.))
            .py(px(9.))
            .border_t_1()
            .border_color(accent.alpha(0.35))
            .bg(bg)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .min_w_0()
                    .child(led_dot(accent, 6.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(TEXT_PRIMARY)
                            .child(status.message.clone()),
                    ),
            )
            .when_some(status.latest_exe_version.as_ref(), |el, ver| {
                el.child(
                    div()
                        .text_xs()
                        .font_family(FONT_MONO)
                        .text_color(accent)
                        .whitespace_nowrap()
                        .child(format!("v{ver}")),
                )
            }),
    )
}

fn render_environment_section(
    data_dir_display: &str,
    on_action: Rc<dyn Fn(SettingsAction, &mut Window, &mut App)>,
) -> Div {
    let copy_cb = on_action;

    faceplate_shell()
        .child(faceplate_header("ENVIRONMENT & MACOS MEMORY ACCESS"))
        .child(kv_row("Active Data Dir", data_dir_display, false))
        .child(kv_row("Rekordbox Profiles", "Embedded in Phasepatch", true))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .px(px(14.))
                .py(px(12.))
                .border_t_1()
                .border_color(BORDER)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(TEXT_PRIMARY)
                                .child("macOS task_for_pid Recovery"),
                        )
                        .child(inline_caption(
                            "If Rekordbox memory access is denied, quit Rekordbox and run the copied re-sign command in Terminal.",
                        )),
                )
                .child(
                    div().flex_shrink_0().child(
                        action_button(
                            "settings-copy-resign",
                            "Copy Re-sign Command",
                            false,
                        )
                        .on_click(move |_, window, cx| {
                            copy_cb(SettingsAction::CopyResignCommand, window, cx);
                        }),
                    ),
                ),
        )
}

fn faceplate_shell() -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(px(8.))
        .bg(BG_SURFACE)
        .border_1()
        .border_color(BORDER)
        .overflow_hidden()
}

fn faceplate_header(title: &'static str) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .px(px(14.))
        .py(px(9.))
        .bg(BG_HEADER.alpha(0.35))
        .border_b_1()
        .border_color(BORDER)
        .child(section_label(title))
}

fn kv_row(label: &'static str, value: &str, top_border: bool) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .px(px(14.))
        .py(px(9.))
        .when(top_border, |el| el.border_t_1().border_color(BORDER))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(TEXT_SECONDARY)
                .whitespace_nowrap()
                .child(label),
        )
        .child(
            div()
                .text_xs()
                .font_family(FONT_MONO)
                .text_color(TEXT_PRIMARY)
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(value.to_string()),
        )
}

fn inline_caption(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(11.))
        .text_color(TEXT_MUTED)
        .child(text.into())
}

fn field_label(text: &'static str) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(TEXT_SECONDARY)
        .whitespace_nowrap()
        .child(text)
}

fn field_row(label: &'static str, input: &Entity<TextInput>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .min_w_0()
        .child(field_label(label))
        .child(input.clone())
}

fn three_col_row(col1: Div, col2: Div, col3: Div) -> Div {
    div()
        .flex()
        .flex_row()
        .items_start()
        .gap(px(12.))
        .w_full()
        .child(col1.flex_1().min_w_0())
        .child(col2.flex_1().min_w_0())
        .child(col3.flex_1().min_w_0())
}

fn toggle_row(
    id: impl Into<ElementId>,
    title: &'static str,
    subtitle: &'static str,
    on: bool,
    top_border: bool,
    on_toggle: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .when(top_border, |el| {
            el.pt(px(10.)).border_t_1().border_color(BORDER)
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w_0()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(TEXT_PRIMARY)
                        .child(title),
                )
                .child(inline_caption(subtitle)),
        )
        .child(toggle_switch(id, on).on_click(move |_, window, cx| {
            on_toggle(window, cx);
        }))
}

fn deck_segment_button(
    id: impl Into<ElementId>,
    label: &'static str,
    active: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .h_full()
        .px(px(10.))
        .rounded(px(4.))
        .border_1()
        .cursor_pointer()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .when(active, |el| {
            el.bg(ACCENT_CYAN_DIM)
                .border_color(ACCENT_CYAN)
                .text_color(ACCENT_CYAN)
        })
        .when(!active, |el| {
            el.border_color(Rgba {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            })
            .text_color(TEXT_SECONDARY)
            .hover(|s| s.bg(BG_HOVER).text_color(TEXT_PRIMARY))
        })
        .on_click(move |_, window, cx| {
            on_click(window, cx);
        })
        .child(label)
}

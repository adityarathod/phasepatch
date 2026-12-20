use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    div, px, App, Context, Div, ElementId, Entity, FontWeight, Rgba, ScrollHandle, SharedString,
    Window,
};

use crate::config::Config;
use crate::engine::{ModuleStatus, TelemetrySnapshot};

use super::text_input::TextInput;
use super::theme::{
    action_button, action_button_with_hint, led_dot, section_label, status_pill, toggle_switch,
    ACCENT_AMBER, ACCENT_AMBER_DIM, ACCENT_CYAN, ACCENT_CYAN_DIM, ACCENT_GREEN, ACCENT_RED, BG_APP,
    BG_ELEVATED, BG_HEADER, BG_HOVER, BG_SURFACE, BORDER, BORDER_STRONG, FONT_MONO, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY,
};

pub struct OutputsFormState {
    // Ableton Link
    pub link_enabled: bool,
    pub link_tolerance: Entity<TextInput>,

    // OSC
    pub osc_enabled: bool,
    pub osc_source: Entity<TextInput>,
    pub osc_destination: Entity<TextInput>,
    pub osc_send_every_nth: Entity<TextInput>,
    pub osc_metadata_interval: Entity<TextInput>,
    pub osc_phrase_format: String, // "string" | "int" | "float"
    pub osc_trigger_autorelease: bool,
    pub osc_master_time: bool,
    pub osc_master_phrase: bool,
    pub osc_n_time: bool,
    pub osc_n_phrase: bool,
    pub osc_master_beat_subdiv: Entity<TextInput>,
    pub osc_master_beat_trigger: Entity<TextInput>,
    pub osc_n_beat_subdiv: Entity<TextInput>,
    pub osc_n_beat_trigger: Entity<TextInput>,

    // sACN
    pub sacn_enabled: bool,
    pub sacn_source: Entity<TextInput>,
    pub sacn_mode: String, // "multicast" | "unicast"
    pub sacn_universe: Entity<TextInput>,
    pub sacn_start_channel: Entity<TextInput>,
    pub sacn_targets: Entity<TextInput>,
    pub sacn_priority: Entity<TextInput>,
    pub sacn_source_name: Entity<TextInput>,

    // File
    pub file_enabled: bool,
    pub file_filename: Entity<TextInput>,

    // Setlist
    pub setlist_enabled: bool,
    pub setlist_filename: Entity<TextInput>,
    pub setlist_separator: Entity<TextInput>,
}

fn raw_or<'a>(config: &'a Config, key: &str, default: &'a str) -> &'a str {
    config.get_raw(key).unwrap_or(default)
}

fn normalize_phrase_format(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "int" => "int".to_string(),
        "float" => "float".to_string(),
        _ => "string".to_string(),
    }
}

fn normalize_sacn_mode(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "unicast" => "unicast".to_string(),
        _ => "multicast".to_string(),
    }
}

impl OutputsFormState {
    pub fn from_config<T: 'static>(config: &Config, cx: &mut Context<T>) -> Self {
        let make_input = |cx: &mut Context<T>, key: &str, default: &str, placeholder: &str| {
            let val = raw_or(config, key, default).to_string();
            let placeholder = placeholder.to_string();
            cx.new(|cx| TextInput::new(cx, val, placeholder).monospace())
        };

        Self {
            // Ableton Link
            link_enabled: config.get_or_default_silent("link.enabled", false),
            link_tolerance: make_input(cx, "link.cumulative_error_tolerance", "0.05", "0.05"),

            // OSC
            osc_enabled: config.get_or_default_silent("osc.enabled", false),
            osc_source: make_input(cx, "osc.source", "127.0.0.1:8888", "127.0.0.1:8888"),
            osc_destination: make_input(cx, "osc.destination", "127.0.0.1:9999", "127.0.0.1:9999"),
            osc_send_every_nth: make_input(cx, "osc.send_every_nth", "2", "2"),
            osc_metadata_interval: make_input(cx, "osc.metadata_interval", "0", "0"),
            osc_phrase_format: normalize_phrase_format(raw_or(
                config,
                "osc.phrase_output_format",
                "string",
            )),
            osc_trigger_autorelease: config.get_or_default_silent("osc.trigger_autorelease", false),
            osc_master_time: config.get_or_default_silent("osc.msg.master/time", true),
            osc_master_phrase: config.get_or_default_silent("osc.msg.master/phrase", true),
            osc_n_time: config.get_or_default_silent("osc.msg.n/time", false),
            osc_n_phrase: config.get_or_default_silent("osc.msg.n/phrase", false),
            osc_master_beat_subdiv: make_input(
                cx,
                "osc.msg.master/beat/subdiv",
                "",
                "e.g. 4, 1, 0.25",
            ),
            osc_master_beat_trigger: make_input(cx, "osc.msg.master/beat/trigger", "", "e.g. 1, 4"),
            osc_n_beat_subdiv: make_input(cx, "osc.msg.n/beat/subdiv", "", "Empty to disable"),
            osc_n_beat_trigger: make_input(cx, "osc.msg.n/beat/trigger", "", "Empty to disable"),

            // sACN
            sacn_enabled: config.get_or_default_silent("sacn.enabled", false),
            sacn_source: make_input(cx, "sacn.source", "0.0.0.0", "0.0.0.0 or ip:port"),
            sacn_mode: normalize_sacn_mode(raw_or(config, "sacn.mode", "multicast")),
            sacn_universe: make_input(cx, "sacn.universe", "1", "1-63999"),
            sacn_start_channel: make_input(cx, "sacn.start_channel", "1", "1-511"),
            sacn_targets: make_input(cx, "sacn.targets", "", "192.168.0.50, ..."),
            sacn_priority: make_input(cx, "sacn.priority", "100", "1-200"),
            sacn_source_name: make_input(cx, "sacn.source_name", "rkbx_link", "rkbx_link"),

            // File
            file_enabled: config.get_or_default_silent("file.enabled", false),
            file_filename: make_input(
                cx,
                "file.filename",
                "current_track.txt",
                "current_track.txt",
            ),

            // Setlist
            setlist_enabled: config.get_or_default_silent("setlist.enabled", false),
            setlist_filename: make_input(cx, "setlist.filename", "setlist.txt", "setlist.txt"),
            setlist_separator: make_input(cx, "setlist.separator", " - ", "-"),
        }
    }

    /// Returns all text input entities so the parent view can subscribe to Changed/Submit events.
    pub fn all_inputs(&self) -> Vec<Entity<TextInput>> {
        vec![
            self.link_tolerance.clone(),
            self.osc_source.clone(),
            self.osc_destination.clone(),
            self.osc_send_every_nth.clone(),
            self.osc_metadata_interval.clone(),
            self.osc_master_beat_subdiv.clone(),
            self.osc_master_beat_trigger.clone(),
            self.osc_n_beat_subdiv.clone(),
            self.osc_n_beat_trigger.clone(),
            self.sacn_source.clone(),
            self.sacn_universe.clone(),
            self.sacn_start_channel.clone(),
            self.sacn_targets.clone(),
            self.sacn_priority.clone(),
            self.sacn_source_name.clone(),
            self.file_filename.clone(),
            self.setlist_filename.clone(),
            self.setlist_separator.clone(),
        ]
    }

    pub fn sync_from_config(&mut self, config: &Config, cx: &mut App) {
        let sync_input = |entity: &Entity<TextInput>, key: &str, default: &str, cx: &mut App| {
            let val = raw_or(config, key, default).to_string();
            entity.update(cx, |input, cx| input.set_value(val, cx));
        };

        // Ableton Link
        self.link_enabled = config.get_or_default_silent("link.enabled", false);
        sync_input(
            &self.link_tolerance,
            "link.cumulative_error_tolerance",
            "0.05",
            cx,
        );

        // OSC
        self.osc_enabled = config.get_or_default_silent("osc.enabled", false);
        sync_input(&self.osc_source, "osc.source", "127.0.0.1:8888", cx);
        sync_input(
            &self.osc_destination,
            "osc.destination",
            "127.0.0.1:9999",
            cx,
        );
        sync_input(&self.osc_send_every_nth, "osc.send_every_nth", "2", cx);
        sync_input(
            &self.osc_metadata_interval,
            "osc.metadata_interval",
            "0",
            cx,
        );
        self.osc_phrase_format =
            normalize_phrase_format(raw_or(config, "osc.phrase_output_format", "string"));
        self.osc_trigger_autorelease =
            config.get_or_default_silent("osc.trigger_autorelease", false);
        self.osc_master_time = config.get_or_default_silent("osc.msg.master/time", true);
        self.osc_master_phrase = config.get_or_default_silent("osc.msg.master/phrase", true);
        self.osc_n_time = config.get_or_default_silent("osc.msg.n/time", false);
        self.osc_n_phrase = config.get_or_default_silent("osc.msg.n/phrase", false);
        sync_input(
            &self.osc_master_beat_subdiv,
            "osc.msg.master/beat/subdiv",
            "",
            cx,
        );
        sync_input(
            &self.osc_master_beat_trigger,
            "osc.msg.master/beat/trigger",
            "",
            cx,
        );
        sync_input(&self.osc_n_beat_subdiv, "osc.msg.n/beat/subdiv", "", cx);
        sync_input(&self.osc_n_beat_trigger, "osc.msg.n/beat/trigger", "", cx);

        // sACN
        self.sacn_enabled = config.get_or_default_silent("sacn.enabled", false);
        sync_input(&self.sacn_source, "sacn.source", "0.0.0.0", cx);
        self.sacn_mode = normalize_sacn_mode(raw_or(config, "sacn.mode", "multicast"));
        sync_input(&self.sacn_universe, "sacn.universe", "1", cx);
        sync_input(&self.sacn_start_channel, "sacn.start_channel", "1", cx);
        sync_input(&self.sacn_targets, "sacn.targets", "", cx);
        sync_input(&self.sacn_priority, "sacn.priority", "100", cx);
        sync_input(&self.sacn_source_name, "sacn.source_name", "rkbx_link", cx);

        // File
        self.file_enabled = config.get_or_default_silent("file.enabled", false);
        sync_input(
            &self.file_filename,
            "file.filename",
            "current_track.txt",
            cx,
        );

        // Setlist
        self.setlist_enabled = config.get_or_default_silent("setlist.enabled", false);
        sync_input(
            &self.setlist_filename,
            "setlist.filename",
            "setlist.txt",
            cx,
        );
        sync_input(&self.setlist_separator, "setlist.separator", " - ", cx);
    }

    pub fn write_into_map(&self, out: &mut HashMap<String, String>, cx: &App) {
        // Ableton Link
        out.insert("link.enabled".to_string(), self.link_enabled.to_string());
        put_input(
            out,
            "link.cumulative_error_tolerance",
            &self.link_tolerance,
            cx,
        );

        // OSC
        out.insert("osc.enabled".to_string(), self.osc_enabled.to_string());
        put_input(out, "osc.source", &self.osc_source, cx);
        put_input(out, "osc.destination", &self.osc_destination, cx);
        put_input(out, "osc.send_every_nth", &self.osc_send_every_nth, cx);
        put_input(
            out,
            "osc.metadata_interval",
            &self.osc_metadata_interval,
            cx,
        );
        out.insert(
            "osc.phrase_output_format".to_string(),
            self.osc_phrase_format.clone(),
        );
        out.insert(
            "osc.trigger_autorelease".to_string(),
            self.osc_trigger_autorelease.to_string(),
        );
        out.insert(
            "osc.msg.master/time".to_string(),
            self.osc_master_time.to_string(),
        );
        out.insert(
            "osc.msg.master/phrase".to_string(),
            self.osc_master_phrase.to_string(),
        );
        out.insert("osc.msg.n/time".to_string(), self.osc_n_time.to_string());
        out.insert(
            "osc.msg.n/phrase".to_string(),
            self.osc_n_phrase.to_string(),
        );
        put_input(
            out,
            "osc.msg.master/beat/subdiv",
            &self.osc_master_beat_subdiv,
            cx,
        );
        put_input(
            out,
            "osc.msg.master/beat/trigger",
            &self.osc_master_beat_trigger,
            cx,
        );
        put_input(out, "osc.msg.n/beat/subdiv", &self.osc_n_beat_subdiv, cx);
        put_input(out, "osc.msg.n/beat/trigger", &self.osc_n_beat_trigger, cx);

        // sACN
        out.insert("sacn.enabled".to_string(), self.sacn_enabled.to_string());
        put_input(out, "sacn.source", &self.sacn_source, cx);
        out.insert("sacn.mode".to_string(), self.sacn_mode.clone());
        put_input(out, "sacn.universe", &self.sacn_universe, cx);
        put_input(out, "sacn.start_channel", &self.sacn_start_channel, cx);
        put_input(out, "sacn.targets", &self.sacn_targets, cx);
        put_input(out, "sacn.priority", &self.sacn_priority, cx);
        put_input(out, "sacn.source_name", &self.sacn_source_name, cx);

        // File
        out.insert("file.enabled".to_string(), self.file_enabled.to_string());
        put_input(out, "file.filename", &self.file_filename, cx);

        // Setlist
        out.insert(
            "setlist.enabled".to_string(),
            self.setlist_enabled.to_string(),
        );
        put_input(out, "setlist.filename", &self.setlist_filename, cx);
        put_input(out, "setlist.separator", &self.setlist_separator, cx);
    }
}

fn put_input(out: &mut HashMap<String, String>, key: &str, entity: &Entity<TextInput>, cx: &App) {
    out.insert(key.to_string(), entity.read(cx).value().trim().to_string());
}

pub enum OutputsAction {
    ToggleModule { id: String, enabled: bool },
    ToggleExpand(String),
    SetOscPhraseFormat(String),
    ToggleOscFlag(&'static str),
    SetSacnMode(String),
    ApplyAndSave,
    Discard,
}

pub fn render_outputs_view(
    form: &OutputsFormState,
    snapshot: &TelemetrySnapshot,
    expanded_modules: &HashSet<String>,
    has_unsaved_changes: bool,
    scroll_handle: &ScrollHandle,
    dirty_notice: Option<&str>,
    on_action: Rc<dyn Fn(OutputsAction, &mut Window, &mut App)>,
) -> Div {
    let find_module = |id: &str| snapshot.modules.iter().find(|m| m.id == id);

    let discard_cb = Rc::clone(&on_action);
    let apply_cb = Rc::clone(&on_action);

    let top_bar_status = if has_unsaved_changes {
        status_pill("Unsaved changes", ACCENT_AMBER, ACCENT_AMBER_DIM)
    } else {
        div()
            .text_size(px(11.))
            .text_color(TEXT_MUTED)
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .child("Select a route to inspect its settings")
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
                        .child("Patch"),
                )
                .child(top_bar_status),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .flex_shrink_0()
                .when(has_unsaved_changes, |el| {
                    el.child(action_button("outputs-discard", "Discard", false).on_click(
                        move |_, window, cx| {
                            discard_cb(OutputsAction::Discard, window, cx);
                        },
                    ))
                })
                .child(
                    action_button_with_hint("outputs-apply-save", "Apply & Save", "⌘S", true)
                        .on_click(move |_, window, cx| {
                            apply_cb(OutputsAction::ApplyAndSave, window, cx);
                        }),
                ),
        );

    let link_unit = render_link_unit(
        form,
        find_module("link"),
        expanded_modules.contains("link"),
        Rc::clone(&on_action),
    );
    let osc_unit = render_osc_unit(
        form,
        find_module("osc"),
        expanded_modules.contains("osc"),
        Rc::clone(&on_action),
    );
    let sacn_unit = render_sacn_unit(
        form,
        find_module("sacn"),
        expanded_modules.contains("sacn"),
        Rc::clone(&on_action),
    );
    let file_unit = render_file_unit(
        form,
        find_module("file"),
        expanded_modules.contains("file"),
        Rc::clone(&on_action),
    );
    let setlist_unit = render_setlist_unit(
        form,
        find_module("setlist"),
        expanded_modules.contains("setlist"),
        on_action,
    );

    let mut rows = div()
        .flex()
        .flex_col()
        .w_full()
        .bg(BG_SURFACE)
        .border_1()
        .border_color(BORDER)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .px(px(12.))
                .h(px(28.))
                .gap(px(8.))
                .bg(BG_HEADER)
                .text_size(px(11.))
                .text_color(TEXT_SECONDARY)
                .child(div().w(px(118.)).flex_shrink_0().child("Protocol"))
                .child(div().w(px(94.)).flex_shrink_0().child("Source"))
                .child(div().flex_1().min_w_0().child("Endpoint / path"))
                .child(div().w(px(125.)).flex_shrink_0().child("Local status"))
                .child(div().w(px(44.)).flex_shrink_0().child("Enable")),
        );
    let mut inspector = None;
    for route in [link_unit, osc_unit, sacn_unit, file_unit, setlist_unit] {
        rows = rows.child(route.row);
        if route.inspector.is_some() {
            inspector = route.inspector;
        }
    }

    div()
        .flex()
        .flex_col()
        .flex_1()
        .h_full()
        .min_w_0()
        .bg(BG_APP)
        .child(top_bar)
        .when_some(dirty_notice, |el, notice| {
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
                .id("outputs-scroll")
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
                        .child(rows)
                        .when_some(inspector, |el, inspector| el.child(inspector)),
                ),
        )
}

fn render_link_unit(
    form: &OutputsFormState,
    status: Option<&ModuleStatus>,
    expanded: bool,
    on_action: Rc<dyn Fn(OutputsAction, &mut Window, &mut App)>,
) -> RouteView {
    let body = if expanded {
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(field_with_caption(
                    "Cumulative Error Tolerance (beats)",
                    "Phase drift limit before forcing Ableton Link beat alignment (default 0.05).",
                    &form.link_tolerance,
                )),
        )
    } else {
        None
    };

    rack_unit(
        "link",
        "Ableton Link",
        form.link_enabled,
        expanded,
        status,
        body,
        on_action,
    )
}

fn render_osc_unit(
    form: &OutputsFormState,
    status: Option<&ModuleStatus>,
    expanded: bool,
    on_action: Rc<dyn Fn(OutputsAction, &mut Window, &mut App)>,
) -> RouteView {
    let body = if expanded {
        let phrase_formats: &[(&str, &str)] =
            &[("string", "String"), ("int", "Int"), ("float", "Float")];

        let phrase_segment = labeled_control(
            "Phrase Output Format",
            segmented_group("osc-phrase-fmt", phrase_formats, &form.osc_phrase_format, {
                let on_action = Rc::clone(&on_action);
                Rc::new(move |val, window, cx| {
                    on_action(OutputsAction::SetOscPhraseFormat(val), window, cx);
                })
            }),
        );

        let flags: &[(&'static str, &str, bool)] = &[
            ("master/time", "master/time", form.osc_master_time),
            ("master/phrase", "master/phrase", form.osc_master_phrase),
            ("n/time", "n/time", form.osc_n_time),
            ("n/phrase", "n/phrase", form.osc_n_phrase),
            (
                "autorelease",
                "trigger autorelease",
                form.osc_trigger_autorelease,
            ),
        ];

        let network_group = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(section_label("NETWORK & RATE"))
            .child(two_col_row(
                field_row("Source Bind Address", &form.osc_source),
                field_row("Destination Address", &form.osc_destination),
            ))
            .child(two_col_row(
                field_row("Send Every Nth Tick", &form.osc_send_every_nth),
                field_row("Metadata Interval (s)", &form.osc_metadata_interval),
            ))
            .child(div().w(px(260.)).child(phrase_segment));

        let routing_group = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .pt(px(10.))
            .border_t_1()
            .border_color(BORDER)
            .child(section_label("ROUTING & BEAT MESSAGES"))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(flags.iter().map(|&(flag_key, label, active)| {
                        let cb = Rc::clone(&on_action);
                        toggle_chip(
                            SharedString::from(format!("osc-flag-{flag_key}")),
                            label,
                            active,
                            move |window, cx| {
                                cb(OutputsAction::ToggleOscFlag(flag_key), window, cx);
                            },
                        )
                    })),
            )
            .child(inline_caption(
                "Comma-separated beat periods (0.25 = 16th, 1 = beat, 4 = bar). Leave blank to disable.",
            ))
            .child(two_col_row(
                field_row("Master Beat Subdivisions", &form.osc_master_beat_subdiv),
                field_row("Master Beat Triggers", &form.osc_master_beat_trigger),
            ))
            .child(two_col_row(
                field_row("Deck N Beat Subdivisions", &form.osc_n_beat_subdiv),
                field_row("Deck N Beat Triggers", &form.osc_n_beat_trigger),
            ));

        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(network_group)
                .child(routing_group),
        )
    } else {
        None
    };

    rack_unit(
        "osc",
        "OSC",
        form.osc_enabled,
        expanded,
        status,
        body,
        on_action,
    )
}

fn render_sacn_unit(
    form: &OutputsFormState,
    status: Option<&ModuleStatus>,
    expanded: bool,
    on_action: Rc<dyn Fn(OutputsAction, &mut Window, &mut App)>,
) -> RouteView {
    let body = if expanded {
        let modes: &[(&str, &str)] = &[("multicast", "Multicast"), ("unicast", "Unicast")];

        let mode_segment = labeled_control(
            "Transmission Mode",
            segmented_group("sacn-mode", modes, &form.sacn_mode, {
                let on_action = Rc::clone(&on_action);
                Rc::new(move |val, window, cx| {
                    on_action(OutputsAction::SetSacnMode(val), window, cx);
                })
            }),
        );

        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(two_col_row(
                    mode_segment,
                    field_row("Source Name", &form.sacn_source_name),
                ))
                .child(two_col_row(
                    field_row("Local Bind Address", &form.sacn_source),
                    field_row("Unicast Targets (CSV)", &form.sacn_targets),
                ))
                .child(three_col_row(
                    field_row("Universe (1–63999)", &form.sacn_universe),
                    field_row("Start Channel (1–511)", &form.sacn_start_channel),
                    field_row("Priority (1–200)", &form.sacn_priority),
                ))
                .child(inline_caption(
                    "DMX channels: start+0 = BPM (0–250), start+1 = wrapping beat counter (0–255).",
                )),
        )
    } else {
        None
    };

    rack_unit(
        "sacn",
        "sACN",
        form.sacn_enabled,
        expanded,
        status,
        body,
        on_action,
    )
}

fn render_file_unit(
    form: &OutputsFormState,
    status: Option<&ModuleStatus>,
    expanded: bool,
    on_action: Rc<dyn Fn(OutputsAction, &mut Window, &mut App)>,
) -> RouteView {
    let body = if expanded {
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(field_with_caption(
                    "Output File Path",
                    "Writes master deck title, artist, and album on track change.",
                    &form.file_filename,
                )),
        )
    } else {
        None
    };

    rack_unit(
        "file",
        "Current Track File",
        form.file_enabled,
        expanded,
        status,
        body,
        on_action,
    )
}

fn render_setlist_unit(
    form: &OutputsFormState,
    status: Option<&ModuleStatus>,
    expanded: bool,
    on_action: Rc<dyn Fn(OutputsAction, &mut Window, &mut App)>,
) -> RouteView {
    let body = if expanded {
        Some(div().flex().flex_col().gap(px(10.)).child(two_col_row(
            field_with_caption(
                "Setlist File Path",
                "Appends timestamped track entries as your set progresses.",
                &form.setlist_filename,
            ),
            field_with_caption(
                "Artist / Title Separator",
                "Delimiter placed between artist and track title.",
                &form.setlist_separator,
            ),
        )))
    } else {
        None
    };

    rack_unit(
        "setlist",
        "Setlist Logger",
        form.setlist_enabled,
        expanded,
        status,
        body,
        on_action,
    )
}

struct RouteView {
    row: Div,
    inspector: Option<Div>,
}

fn rack_unit(
    module_id: &'static str,
    title: &'static str,
    enabled: bool,
    expanded: bool,
    status: Option<&ModuleStatus>,
    drawer_body: Option<Div>,
    on_action: Rc<dyn Fn(OutputsAction, &mut Window, &mut App)>,
) -> RouteView {
    let (led_color, local_status) = route_status(enabled, status);
    let summary = status
        .map(|s| s.summary.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("—");
    let scope = if module_id == "osc" {
        "Master / deck"
    } else {
        "Master"
    };
    let select_cb = Rc::clone(&on_action);
    let toggle_cb = on_action;

    let row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .px(px(12.))
        .h(px(40.))
        .border_t_1()
        .border_color(BORDER)
        .when(expanded, |el| el.bg(ACCENT_CYAN_DIM))
        .child(
            div()
                .id(SharedString::from(format!("route-{module_id}")))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .flex_1()
                .min_w_0()
                .h_full()
                .cursor_pointer()
                .hover(|el| el.bg(BG_HOVER))
                .on_click(move |_, window, cx| {
                    select_cb(
                        OutputsAction::ToggleExpand(module_id.to_string()),
                        window,
                        cx,
                    )
                })
                .child(
                    div()
                        .w(px(118.))
                        .flex_shrink_0()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if expanded { ACCENT_CYAN } else { TEXT_PRIMARY })
                        .child(title),
                )
                .child(
                    div()
                        .w(px(94.))
                        .flex_shrink_0()
                        .text_size(px(11.))
                        .text_color(TEXT_SECONDARY)
                        .child(scope),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .font_family(FONT_MONO)
                        .text_size(px(11.))
                        .text_color(TEXT_SECONDARY)
                        .child(summary.to_string()),
                )
                .child(
                    div()
                        .w(px(125.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(led_dot(led_color, 6.))
                        .child(
                            div()
                                .text_color(led_color)
                                .text_size(px(11.))
                                .child(local_status),
                        ),
                ),
        )
        .child(
            div()
                .w(px(44.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    toggle_switch(
                        SharedString::from(format!("toggle-output-{module_id}")),
                        enabled,
                    )
                    .on_click(move |_, window, cx| {
                        toggle_cb(
                            OutputsAction::ToggleModule {
                                id: module_id.to_string(),
                                enabled: !enabled,
                            },
                            window,
                            cx,
                        )
                    }),
                ),
        );

    let inspector = drawer_body.map(|body| {
        let mut inspector = div().flex().flex_col().bg(BG_SURFACE).border_1().border_color(BORDER)
            .child(div().flex().items_center().justify_between().px(px(12.)).py(px(8.)).bg(BG_HEADER)
                .border_b_1().border_color(BORDER)
                .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(TEXT_PRIMARY).child(title))
                .child(div().text_size(px(11.)).text_color(TEXT_MUTED).child("Applying parameter changes restarts this route")));
        if let Some(status) = status {
            let health = &status.health;
            let activity = if module_id == "link" { "local session commits" } else if matches!(module_id, "file" | "setlist") { "local writes" } else { "local sends" };
            let age = health.last_success.map(|at| format!("last success {:.1}s ago", at.elapsed().as_secs_f32())).unwrap_or_else(|| "no successful activity yet".into());
            let detail = format!("{} {activity} · {} failures · {age}", health.successful, health.failures);
            inspector = inspector.child(div().flex().flex_col().gap(px(4.)).px(px(12.)).py(px(8.)).border_b_1().border_color(BORDER)
                .child(div().text_xs().font_family(FONT_MONO).text_color(TEXT_SECONDARY).child(status.summary.clone()))
                .child(div().text_xs().text_color(TEXT_SECONDARY).child(detail))
                .when(matches!(module_id, "osc" | "sacn"), |el| el.child(inline_caption("UDP delivery is unverified.")))
                .when(module_id == "link", |el| el.child(inline_caption("Peer visibility alone does not establish remote synchronization. Link free-runs without a source.")))
                .when_some(status.error.as_ref(), |el, error| el.child(div().text_xs().text_color(ACCENT_RED).child(error.clone())))
                .when_some(health.last_error.as_ref(), |el, error| {
                    let caption = if health.faulted() { "Latest failure" } else { "Previous failure" };
                    el.child(div().text_xs().text_color(if health.faulted() { ACCENT_RED } else { TEXT_MUTED }).child(format!("{caption}: {error}")))
                }));
        }
        inspector.child(div().px(px(12.)).py(px(12.)).child(body))
    });
    RouteView { row, inspector }
}

fn route_status(enabled: bool, status: Option<&ModuleStatus>) -> (Rgba, String) {
    match status {
        Some(m) if m.error.is_some() || m.health.faulted() => (ACCENT_RED, "Error".into()),
        Some(m) if m.active => {
            if let Some(peers) = m.health.peer_count {
                let color = if peers == 0 {
                    ACCENT_AMBER
                } else {
                    ACCENT_GREEN
                };
                return (
                    color,
                    format!("{peers} peer{}", if peers == 1 { "" } else { "s" }),
                );
            }
            if let Some(success) = m.health.last_success {
                let age = success.elapsed().as_secs_f32();
                let caption = if matches!(m.id.as_str(), "file" | "setlist") {
                    "Wrote locally"
                } else if age < 1.0 {
                    "Sending locally"
                } else {
                    "Sent locally"
                };
                (ACCENT_GREEN, caption.into())
            } else {
                (ACCENT_AMBER, "Ready · idle".into())
            }
        }
        Some(m) if m.enabled => (ACCENT_AMBER, "Uninitialized".into()),
        None if enabled => (ACCENT_AMBER, "Pending".into()),
        _ => (TEXT_MUTED, "Disabled".into()),
    }
}

fn two_col_row(left: Div, right: Div) -> Div {
    div()
        .flex()
        .flex_row()
        .items_start()
        .gap(px(12.))
        .w_full()
        .child(left.flex_1().min_w_0())
        .child(right.flex_1().min_w_0())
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

fn inline_caption(text: &'static str) -> Div {
    div().text_size(px(11.)).text_color(TEXT_MUTED).child(text)
}

fn field_row(label: &'static str, input: &Entity<TextInput>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .min_w_0()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(TEXT_SECONDARY)
                .whitespace_nowrap()
                .child(label),
        )
        .child(input.clone())
}

fn field_with_caption(
    label: &'static str,
    caption: &'static str,
    input: &Entity<TextInput>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .min_w_0()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(TEXT_SECONDARY)
                .whitespace_nowrap()
                .child(label),
        )
        .child(inline_caption(caption))
        .child(input.clone())
}

fn labeled_control(label: &'static str, control: Div) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .min_w_0()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(TEXT_SECONDARY)
                .whitespace_nowrap()
                .child(label),
        )
        .child(control)
}

fn segmented_group(
    id_prefix: &'static str,
    options: &[(&str, &str)],
    selected: &str,
    on_select: Rc<dyn Fn(String, &mut Window, &mut App)>,
) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .h(px(30.))
        .p(px(2.))
        .gap(px(2.))
        .rounded(px(6.))
        .bg(BG_ELEVATED)
        .border_1()
        .border_color(BORDER)
        .children(options.iter().map(|&(value, label)| {
            let active = selected.eq_ignore_ascii_case(value);
            let val_owned = value.to_string();
            let cb = Rc::clone(&on_select);
            div()
                .id(SharedString::from(format!("{id_prefix}-{value}")))
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .h_full()
                .px(px(8.))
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
                    cb(val_owned.clone(), window, cx);
                })
                .child(label.to_string())
        }))
}

fn toggle_chip(
    id: impl Into<ElementId>,
    label: &str,
    active: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let dot_color = if active { ACCENT_CYAN } else { TEXT_MUTED };

    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .px(px(10.))
        .py(px(5.))
        .rounded(px(6.))
        .border_1()
        .cursor_pointer()
        .text_xs()
        .font_family(FONT_MONO)
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .when(active, |el| {
            el.bg(ACCENT_CYAN_DIM)
                .border_color(ACCENT_CYAN.alpha(0.7))
                .text_color(TEXT_PRIMARY)
                .hover(|s| s.opacity(0.88))
        })
        .when(!active, |el| {
            el.bg(BG_ELEVATED)
                .border_color(BORDER)
                .text_color(TEXT_MUTED)
                .hover(|s| {
                    s.bg(BG_HOVER)
                        .border_color(BORDER_STRONG)
                        .text_color(TEXT_SECONDARY)
                })
        })
        .on_click(move |_, window, cx| {
            on_click(window, cx);
        })
        .child(led_dot(dot_color, 6.0))
        .child(label.to_string())
}

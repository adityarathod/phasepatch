use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    div, px, App, ClickEvent, Div, ElementId, FontWeight, Rgba, ScrollHandle, SharedString, Window,
};

use crate::log::{LogEntry, LogLevel};
use crate::ui::theme::{
    action_button, led_dot, ACCENT_AMBER, ACCENT_AMBER_DIM, ACCENT_CYAN, ACCENT_CYAN_DIM,
    ACCENT_GREEN, ACCENT_GREEN_DIM, ACCENT_RED, ACCENT_RED_DIM, BG_APP, BG_ELEVATED, BG_HEADER,
    BG_HOVER, BG_SURFACE, BORDER, FONT_MONO, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};

const FILTER_ORDER: [LogFilter; 6] = [
    LogFilter::All,
    LogFilter::Error,
    LogFilter::Warning,
    LogFilter::Good,
    LogFilter::Info,
    LogFilter::Debug,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFilter {
    All,
    Debug,
    Info,
    Good,
    Warning,
    Error,
}

impl LogFilter {
    pub fn matches(self, level: LogLevel) -> bool {
        match self {
            Self::All => true,
            Self::Debug => level == LogLevel::Debug,
            Self::Info => level == LogLevel::Info,
            Self::Good => level == LogLevel::Good,
            Self::Warning => level == LogLevel::Warning,
            Self::Error => level == LogLevel::Error,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Debug => "Debug",
            Self::Info => "Info",
            Self::Good => "Good",
            Self::Warning => "Warn",
            Self::Error => "Error",
        }
    }
}

pub enum LogsAction {
    SetFilter(LogFilter),
    CopyLogs,
    ClearLogs,
}

pub fn render_logs_view(
    entries: &[LogEntry],
    filter: LogFilter,
    scroll_handle: &ScrollHandle,
    copied_notice: bool,
    on_action: Rc<dyn Fn(LogsAction, &mut Window, &mut App)>,
) -> Div {
    let filtered: Vec<&LogEntry> = entries
        .iter()
        .rev()
        .filter(|entry| filter.matches(entry.level))
        .collect();

    let toolbar = render_toolbar(entries, filter, filtered.len(), copied_notice, on_action);

    let mut console = div()
        .id("logs-scroll")
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .overflow_y_scroll()
        .track_scroll(scroll_handle)
        .px(px(10.))
        .py(px(8.))
        .gap(px(1.))
        .bg(BG_APP);

    if filtered.is_empty() {
        let (headline, detail) = if entries.is_empty() {
            (
                "No log entries yet".to_string(),
                "Engine events, Rekordbox link status, and output diagnostics will appear here.",
            )
        } else {
            (
                format!("No {} log entries", filter.label().to_lowercase()),
                "Select another filter in the toolbar to inspect other events.",
            )
        };

        console = console.child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .justify_center()
                .py(px(48.))
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.))
                        .child(led_dot(TEXT_MUTED, 6.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(TEXT_SECONDARY)
                                .child(headline),
                        ),
                )
                .child(div().text_xs().text_color(TEXT_MUTED).child(detail)),
        );
    } else {
        for (idx, entry) in filtered.into_iter().enumerate() {
            console = console.child(render_log_row(entry, idx));
        }
    }

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h_full()
        .bg(BG_APP)
        .child(toolbar)
        .child(console)
}

fn render_toolbar(
    entries: &[LogEntry],
    active_filter: LogFilter,
    filtered_count: usize,
    copied_notice: bool,
    on_action: Rc<dyn Fn(LogsAction, &mut Window, &mut App)>,
) -> Div {
    let mut filter_tray = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.))
        .p(px(2.))
        .rounded(px(6.))
        .bg(BG_ELEVATED)
        .border_1()
        .border_color(BORDER);

    for candidate in FILTER_ORDER {
        let count = entries.iter().filter(|e| candidate.matches(e.level)).count();
        let is_active = candidate == active_filter;
        let click_cb = Rc::clone(&on_action);
        let btn_id = ElementId::Name(SharedString::from(format!(
            "logs-filter-{}",
            candidate.label().to_lowercase()
        )));

        let count_color = if candidate == LogFilter::Error && count > 0 {
            ACCENT_RED
        } else if is_active {
            ACCENT_CYAN
        } else if count > 0 {
            match candidate {
                LogFilter::Warning => ACCENT_AMBER,
                _ => TEXT_SECONDARY,
            }
        } else {
            TEXT_MUTED.alpha(0.65)
        };

        let btn = div()
            .id(btn_id)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(5.))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(4.))
            .cursor_pointer()
            .when(is_active, |el| {
                el.bg(ACCENT_CYAN_DIM).text_color(ACCENT_CYAN)
            })
            .when(!is_active, |el| {
                el.text_color(TEXT_SECONDARY)
                    .hover(|s| s.bg(BG_HOVER).text_color(TEXT_PRIMARY))
            })
            .on_click(move |_: &ClickEvent, window, cx| {
                click_cb(LogsAction::SetFilter(candidate), window, cx);
            })
            .child(
                div()
                    .text_xs()
                    .font_weight(if is_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .whitespace_nowrap()
                    .child(candidate.label()),
            )
            .child(
                div()
                    .font_family(FONT_MONO)
                    .text_size(px(10.))
                    .font_weight(if candidate == LogFilter::Error && count > 0 {
                        FontWeight::BOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(count_color)
                    .whitespace_nowrap()
                    .child(count.to_string()),
            );

        filter_tray = filter_tray.child(btn);
    }

    let copy_cb = Rc::clone(&on_action);
    let copy_label = if copied_notice { "Copied" } else { "Copy" };
    let copy_btn = action_button("copy-logs", copy_label, false)
        .when(copied_notice, |el| {
            el.text_color(ACCENT_GREEN)
                .border_color(ACCENT_GREEN.alpha(0.5))
        })
        .on_click(move |_: &ClickEvent, window, cx| {
            copy_cb(LogsAction::CopyLogs, window, cx);
        });

    let clear_cb = Rc::clone(&on_action);
    let clear_btn = action_button("clear-logs", "Clear", false).on_click(
        move |_: &ClickEvent, window, cx| {
            clear_cb(LogsAction::ClearLogs, window, cx);
        },
    );

    let right_controls = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .flex_shrink_0()
        .child(
            div()
                .font_family(FONT_MONO)
                .text_size(px(11.))
                .text_color(TEXT_MUTED)
                .whitespace_nowrap()
                .child(format!("{filtered_count} / {}", entries.len())),
        )
        .child(copy_btn)
        .child(clear_btn);

    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .px(px(14.))
        .py(px(8.))
        .bg(BG_HEADER)
        .border_b_1()
        .border_color(BORDER)
        .child(filter_tray)
        .child(right_controls)
}

fn render_log_row(entry: &LogEntry, row_idx: usize) -> Div {
    let (badge_label, badge_color, badge_bg) = level_badge_style(entry.level);
    let msg_color = if entry.level == LogLevel::Debug {
        TEXT_SECONDARY
    } else {
        TEXT_PRIMARY
    };

    div()
        .flex()
        .flex_row()
        .items_start()
        .gap(px(8.))
        .px(px(8.))
        .py(px(3.))
        .rounded(px(3.))
        .when(row_idx % 2 == 1, |el| el.bg(BG_SURFACE.alpha(0.45)))
        .hover(|s| s.bg(BG_SURFACE))
        .child(
            div()
                .w(px(60.))
                .flex_shrink_0()
                .font_family(FONT_MONO)
                .text_size(px(11.))
                .text_color(TEXT_MUTED)
                .whitespace_nowrap()
                .child(entry.timestamp.clone()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(34.))
                .flex_shrink_0()
                .py(px(1.))
                .rounded(px(3.))
                .bg(badge_bg)
                .font_family(FONT_MONO)
                .text_size(px(10.))
                .font_weight(FontWeight::BOLD)
                .text_color(badge_color)
                .whitespace_nowrap()
                .child(badge_label),
        )
        .child(
            div()
                .w(px(108.))
                .flex_shrink_0()
                .font_family(FONT_MONO)
                .text_size(px(11.))
                .text_color(TEXT_SECONDARY)
                .truncate()
                .child(format!("[{}]", entry.source)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_family(FONT_MONO)
                .text_size(px(11.))
                .text_color(msg_color)
                .child(entry.message.clone()),
        )
}

fn level_badge_style(level: LogLevel) -> (&'static str, Rgba, Rgba) {
    match level {
        LogLevel::Debug => ("DBG", ACCENT_CYAN, ACCENT_CYAN_DIM),
        LogLevel::Good => ("OK", ACCENT_GREEN, ACCENT_GREEN_DIM),
        LogLevel::Info => ("INF", TEXT_SECONDARY, BG_ELEVATED),
        LogLevel::Warning => ("WRN", ACCENT_AMBER, ACCENT_AMBER_DIM),
        LogLevel::Error => ("ERR", ACCENT_RED, ACCENT_RED_DIM),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_filter_matches_expected_levels() {
        let levels = [
            LogLevel::Debug,
            LogLevel::Good,
            LogLevel::Info,
            LogLevel::Warning,
            LogLevel::Error,
        ];

        for level in levels {
            assert!(LogFilter::All.matches(level));
        }
        assert!(LogFilter::Debug.matches(LogLevel::Debug));
        assert!(!LogFilter::Debug.matches(LogLevel::Info));
        assert!(LogFilter::Good.matches(LogLevel::Good));
        assert!(!LogFilter::Good.matches(LogLevel::Error));
        assert!(LogFilter::Info.matches(LogLevel::Info));
        assert!(LogFilter::Warning.matches(LogLevel::Warning));
        assert!(LogFilter::Error.matches(LogLevel::Error));
        assert!(!LogFilter::Error.matches(LogLevel::Warning));
    }

    #[test]
    fn log_filter_labels_are_non_empty() {
        for filter in FILTER_ORDER {
            assert!(!filter.label().is_empty());
        }
    }
}

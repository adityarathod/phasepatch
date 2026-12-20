use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::prelude::*;
use gpui::{div, px, App, Div, FontWeight, ScrollHandle, Window};

use crate::engine::{HistoryEntry, TelemetrySnapshot};
use crate::ui::theme::{
    action_button, BG_APP, BG_HEADER, BG_SURFACE, BORDER, FONT_MONO, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY,
};

fn timestamp(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        % 86_400;
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

fn csv_field(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

pub fn history_csv(entries: &[HistoryEntry]) -> String {
    let mut csv = String::from("unix_timestamp,deck,track,artist,transition\n");
    for entry in entries {
        let epoch = entry
            .timestamp
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        csv.push_str(&format!(
            "{epoch},{},{},{},{}\n",
            entry.deck + 1,
            csv_field(&entry.track.title),
            csv_field(&entry.track.artist),
            csv_field(entry.kind.label())
        ));
    }
    csv
}

fn row() -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.))
        .px(px(12.))
        .border_b_1()
        .border_color(BORDER)
        .min_w_0()
}

fn cell(value: impl Into<gpui::SharedString>, width: f32) -> Div {
    div()
        .w(px(width))
        .flex_shrink_0()
        .truncate()
        .child(value.into())
}

pub fn render_history_view(
    snapshot: &TelemetrySnapshot,
    scroll_handle: &ScrollHandle,
    on_export: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let mut tools = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .px(px(12.))
        .h(px(36.))
        .flex_shrink_0()
        .bg(BG_HEADER)
        .border_b_1()
        .border_color(BORDER)
        .child(
            div()
                .text_color(TEXT_SECONDARY)
                .text_xs()
                .child(format!("{} observed master tracks", snapshot.history.len())),
        )
        .child(
            action_button("copy-history", "Copy CSV", false)
                .on_click(move |_, window, cx| on_export(window, cx)),
        );
    if let Some(path) = &snapshot.setlist_path {
        let path = PathBuf::from(path);
        let absolute = if path.is_absolute() {
            path
        } else {
            std::env::current_dir().unwrap_or_default().join(path)
        };
        tools = tools.child(
            action_button("reveal-setlist", "Reveal setlist", false)
                .on_click(move |_, _, cx| cx.reveal_path(&absolute)),
        );
    }
    let heading = row()
        .h(px(28.))
        .bg(BG_SURFACE)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(TEXT_MUTED)
        .child(cell("Time (UTC)", 86.))
        .child(cell("Deck", 42.))
        .child(div().flex_1().min_w_0().child("Track"))
        .child(div().flex_1().min_w_0().child("Artist"))
        .child(cell("Event", 124.));
    let mut body = div()
        .id("history-scroll")
        .flex_1()
        .flex()
        .flex_col()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(scroll_handle)
        .bg(BG_APP);
    for item in snapshot.history.iter() {
        body = body.child(
            row()
                .min_h(px(31.))
                .text_xs()
                .text_color(TEXT_PRIMARY)
                .child(
                    cell(timestamp(item.timestamp), 86.)
                        .font_family(FONT_MONO)
                        .text_color(TEXT_SECONDARY),
                )
                .child(cell(format!("D{}", item.deck + 1), 42.).font_weight(FontWeight::MEDIUM))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(item.track.title.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(TEXT_SECONDARY)
                        .child(item.track.artist.clone()),
                )
                .child(cell(item.kind.label(), 124.).text_color(TEXT_SECONDARY)),
        );
    }
    if snapshot.history.is_empty() {
        body = body.child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(TEXT_MUTED)
                .child("Master-track observations will appear after attachment."),
        );
    }
    div()
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .min_w_0()
        .child(tools)
        .child(heading)
        .child(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::beatkeeper::TrackInfo;
    use crate::engine::HistoryKind;

    #[test]
    fn csv_preserves_unicode_and_escapes_quotes() {
        let entry = HistoryEntry {
            timestamp: UNIX_EPOCH,
            deck: 1,
            track: TrackInfo {
                title: "A, \"B\"".into(),
                artist: "花".into(),
                album: String::new(),
            },
            kind: HistoryKind::Handover,
        };
        assert_eq!(history_csv(&[entry]), "unix_timestamp,deck,track,artist,transition\n0,2,\"A, \"\"B\"\"\",\"花\",\"Master handover\"\n");
    }
}

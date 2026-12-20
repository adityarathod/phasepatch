use std::array;
use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{div, px, App, Context, Div, FocusHandle, FontWeight, SharedString, Window};

use crate::analysis::{load_track_analysis, AnalysisState};
use crate::engine::{ConnectionState, DeckSnapshot, TelemetrySnapshot};
use crate::ui::theme::{
    format_pitch_delta, format_time, led_dot, ACCENT_CYAN, ACCENT_RED, BG_APP, BG_ELEVATED,
    BG_HEADER, BG_HOVER, BG_SURFACE, BORDER, BORDER_STRONG, FONT_SANS, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY,
};
use crate::ui::waveform_view::{
    detail_plot, overview_plot, OverviewCache, PlotClick, SharedOverviewCache, Viewport, WaveMode,
    THREE_BAND_HIGH_COLOR, THREE_BAND_LOW_COLOR, THREE_BAND_MID_COLOR, THREE_BAND_OVERLAP_COLOR,
};

const PREFERENCES_PATH: &str = "monitor.preferences";
const ZOOM_PRESETS: [f64; 4] = [8., 16., 32., 64.];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonitorLayout {
    Extended,
    Stack,
    Clock,
}

impl MonitorLayout {
    pub fn label(self) -> &'static str {
        match self {
            Self::Extended => "Extended",
            Self::Stack => "Stack",
            Self::Clock => "Clock",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Extended => Self::Stack,
            Self::Stack => Self::Clock,
            Self::Clock => Self::Extended,
        }
    }
}

#[derive(Clone, Copy)]
pub enum LiveAction {
    Layout,
    DeckCount,
    CycleSubset,
    WaveMode,
    Zoom(bool),
    Follow,
    Inspect { deck: usize, position: f64 },
    Focus(usize),
    OpenSetup,
}

type Action = Rc<dyn Fn(LiveAction, &mut Window, &mut App)>;

pub struct MonitorState {
    layout: MonitorLayout,
    visible_count: usize,
    subset_start: usize,
    zoom_index: usize,
    mode: WaveMode,
    focused: Option<usize>,
    inspecting: [Option<f64>; 4],
    track_identity: [Option<(u64, u64)>; 4],
    overview: [SharedOverviewCache; 4],
}

impl Default for MonitorState {
    fn default() -> Self {
        Self {
            layout: MonitorLayout::Extended,
            visible_count: 2,
            subset_start: 0,
            zoom_index: 1,
            mode: WaveMode::Rgb,
            focused: None,
            inspecting: [None; 4],
            track_identity: [None; 4],
            overview: array::from_fn(|_| Rc::new(RefCell::new(OverviewCache::default()))),
        }
    }
}

impl MonitorState {
    pub fn load() -> Self {
        let mut state = Self::default();
        if let Ok(text) = fs::read_to_string(PREFERENCES_PATH) {
            for line in text.lines() {
                if let Some((key, value)) = line.split_once('=') {
                    match key {
                        "layout" => {
                            state.layout = match value {
                                "Stack" => MonitorLayout::Stack,
                                "Clock" => MonitorLayout::Clock,
                                _ => MonitorLayout::Extended,
                            }
                        }
                        "visible_decks" => {
                            state.visible_count = value.parse::<usize>().unwrap_or(2).clamp(1, 4)
                        }
                        "subset_start" => {
                            state.subset_start = value.parse::<usize>().unwrap_or(0).min(5)
                        }
                        "zoom" => state.zoom_index = value.parse::<usize>().unwrap_or(1).min(3),
                        "waveform" => {
                            state.mode = match value {
                                "3-band" => WaveMode::ThreeBand,
                                "Mono" => WaveMode::Mono,
                                _ => WaveMode::Rgb,
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        state
    }

    pub fn save(&self) -> std::io::Result<()> {
        let temp = format!("{PREFERENCES_PATH}.tmp");
        fs::write(
            &temp,
            format!(
                "layout={}\nvisible_decks={}\nsubset_start={}\nzoom={}\nwaveform={}\n",
                self.layout.label(),
                self.visible_count,
                self.subset_start,
                self.zoom_index,
                self.mode.label()
            ),
        )?;
        fs::rename(temp, PREFERENCES_PATH)
    }

    pub fn sync(&mut self, snapshot: &TelemetrySnapshot) {
        for deck in &snapshot.decks {
            if deck.index >= 4 {
                continue;
            }
            let identity = (deck.connection_epoch, deck.generation);
            if self.track_identity[deck.index] != Some(identity) {
                self.inspecting[deck.index] = None;
                self.track_identity[deck.index] = Some(identity);
                self.overview[deck.index] = Rc::new(RefCell::new(OverviewCache::default()));
            } else if !deck.loaded {
                self.inspecting[deck.index] = None;
            }
        }
        if self
            .focused
            .is_some_and(|idx| idx >= snapshot.decks_configured)
        {
            self.focused = None;
        }
    }

    fn visible_indices(&self, configured: usize) -> Vec<usize> {
        if let Some(focus) = self.focused.filter(|idx| *idx < configured) {
            return vec![focus];
        }
        let subsets = deck_subsets(configured, self.visible_count);
        subsets[self.subset_start.min(subsets.len() - 1)].clone()
    }

    /// Returns true for a persisted view preference change.
    pub fn handle(&mut self, action: LiveAction, snapshot: &TelemetrySnapshot) -> bool {
        match action {
            LiveAction::Layout => self.layout = self.layout.next(),
            LiveAction::WaveMode => self.mode = self.mode.next(),
            LiveAction::DeckCount => {
                self.focused = None;
                let configured = snapshot.decks_configured.clamp(1, 4);
                self.visible_count = self.visible_count.min(configured) % configured + 1;
                self.subset_start = 0;
            }
            LiveAction::CycleSubset => {
                let sets = deck_subsets(snapshot.decks_configured, self.visible_count).len();
                self.subset_start = (self.subset_start.min(sets - 1) + 1) % sets;
                self.focused = None;
            }
            LiveAction::Zoom(inward) => {
                self.zoom_index = if inward {
                    self.zoom_index.saturating_sub(1)
                } else {
                    (self.zoom_index + 1).min(3)
                };
            }
            LiveAction::Follow => {
                self.inspecting.fill(None);
                return false;
            }
            LiveAction::Inspect { deck, position } if deck < 4 && position.is_finite() => {
                let duration = snapshot
                    .decks
                    .iter()
                    .find(|d| d.index == deck)
                    .and_then(|d| d.analysis.as_ref())
                    .and_then(|a| a.duration);
                self.inspecting[deck] = Some(position.max(0.).min(duration.unwrap_or(f64::MAX)));
                return false;
            }
            LiveAction::Focus(index) => {
                self.focused = if self.focused == Some(index) {
                    None
                } else {
                    Some(index)
                };
                return false;
            }
            _ => return false,
        }
        true
    }

    fn inspecting(&self) -> bool {
        self.inspecting.iter().any(Option::is_some)
    }
}

/// Enumerate all deck subsets, in stable deck order, independently of master.
fn deck_subsets(configured: usize, visible: usize) -> Vec<Vec<usize>> {
    let configured = configured.min(4);
    let visible = visible.min(configured);
    (0u32..(1u32 << configured))
        .filter(|bits| bits.count_ones() as usize == visible)
        .map(|bits| {
            (0..configured)
                .filter(|index| bits & (1 << index) != 0)
                .collect()
        })
        .collect()
}

fn action_control(
    id: &'static str,
    title: impl Into<SharedString>,
    active: bool,
    action: LiveAction,
    cb: Action,
) -> impl IntoElement {
    let hint = match action {
        LiveAction::Layout => "Cycle Extended, Stack and Clock layouts",
        LiveAction::DeckCount => "Change the visible deck count",
        LiveAction::CycleSubset => "Choose another visible deck subset",
        LiveAction::WaveMode => "Cycle RGB, three-band and mono waveforms",
        LiveAction::Zoom(true) => "Zoom in (+)",
        LiveAction::Zoom(false) => "Zoom out (−)",
        LiveAction::Follow => "Return to live source position (F)",
        _ => "Monitor",
    };
    div()
        .id(id)
        .tooltip(move |_, cx| cx.new(|_| TitleTooltip(hint.to_string())).into())
        .px(px(7.))
        .h(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(if active { ACCENT_CYAN } else { BORDER })
        .bg(if active { BORDER_STRONG } else { BG_ELEVATED })
        .text_size(px(11.))
        .text_color(if active { TEXT_PRIMARY } else { TEXT_SECONDARY })
        .cursor_pointer()
        .whitespace_nowrap()
        .on_click(move |_, window, cx| cb(action, window, cx))
        .hover(|s| s.bg(BG_HOVER))
        .child(title.into())
}

pub fn render_monitor_controls(
    state: &MonitorState,
    snapshot: &TelemetrySnapshot,
    compact: bool,
    on_action: Action,
) -> Div {
    let indices = state.visible_indices(snapshot.decks_configured);
    let count = indices.len();
    let subset = indices
        .iter()
        .map(|idx| (idx + 1).to_string())
        .collect::<Vec<_>>()
        .join("/");
    let subset = format!("D{subset}");
    let inspecting = state.inspecting();
    div()
        .flex()
        .items_center()
        .gap(px(if compact { 3. } else { 5. }))
        .child(action_control(
            "monitor-layout",
            state.layout.label(),
            false,
            LiveAction::Layout,
            on_action.clone(),
        ))
        .child(action_control(
            "monitor-decks",
            format!("{count}D"),
            false,
            LiveAction::DeckCount,
            on_action.clone(),
        ))
        .when(count < snapshot.decks_configured, |el| {
            el.child(action_control(
                "monitor-subset",
                subset,
                false,
                LiveAction::CycleSubset,
                on_action.clone(),
            ))
        })
        .child(action_control(
            "monitor-zoom-out",
            "−",
            false,
            LiveAction::Zoom(false),
            on_action.clone(),
        ))
        .child(
            div()
                .w(px(28.))
                .text_size(px(11.))
                .text_center()
                .child(format!("{}s", ZOOM_PRESETS[state.zoom_index])),
        )
        .child(action_control(
            "monitor-zoom-in",
            "+",
            false,
            LiveAction::Zoom(true),
            on_action.clone(),
        ))
        .child(action_control(
            "monitor-mode",
            state.mode.label(),
            true,
            LiveAction::WaveMode,
            on_action.clone(),
        ))
        .child(action_control(
            "monitor-follow",
            if inspecting {
                "Inspect · Live"
            } else {
                "Follow"
            },
            !inspecting,
            LiveAction::Follow,
            on_action,
        ))
}

fn source_position(deck: &DeckSnapshot, now: Instant) -> Option<f64> {
    let position = deck.raw_position?;
    let age = now.saturating_duration_since(deck.sample_at?);
    if age > Duration::from_millis(300) {
        return Some(position);
    }
    let extrapolated = if deck.moving && age <= Duration::from_millis(100) {
        position + age.as_secs_f64().min(0.045) * deck.playback_rate.unwrap_or(0.)
    } else {
        position
    };
    Some(extrapolated.max(0.))
}

fn timing_current(deck: &DeckSnapshot, now: Instant) -> bool {
    deck.loaded
        && deck.available
        && deck.raw_position.is_some()
        && deck
            .sample_at
            .is_some_and(|t| now.saturating_duration_since(t) <= Duration::from_millis(300))
}

struct DeckReadout {
    bpm: String,
    pitch: String,
    elapsed: String,
    remaining: String,
    current_phrase: String,
    next_phrase: String,
    next_beats: Option<usize>,
    beat: Option<usize>,
}

impl DeckReadout {
    fn from_deck(deck: &DeckSnapshot, now: Instant) -> Self {
        let valid = timing_current(deck, now);
        let position = if valid {
            source_position(deck, now)
        } else {
            None
        };
        let bpm = if valid { deck.measured_bpm } else { None };
        let mut result = Self {
            bpm: bpm
                .map(|b| format!("{b:.2}"))
                .unwrap_or_else(|| "—".to_string()),
            pitch: bpm
                .and_then(|b| format_pitch_delta(b, deck.original_bpm))
                .unwrap_or_else(|| "—".to_string()),
            elapsed: position
                .map(|p| format_time(p as f32))
                .unwrap_or_else(|| "—".to_string()),
            remaining: "—".to_string(),
            current_phrase: "—".to_string(),
            next_phrase: "—".to_string(),
            next_beats: None,
            beat: None,
        };
        if let (Some(position), Some(analysis)) = (position, deck.analysis.as_ref()) {
            if let Some(duration) = analysis.duration {
                result.remaining =
                    format!("−{}", format_time((duration - position).max(0.) as f32));
            }
            let grid_index = analysis.grid.partition_point(|b| b.time <= position);
            if grid_index > 0 {
                result.beat = Some(usize::from(
                    analysis.grid[grid_index - 1].number.saturating_sub(1),
                ));
            }
            let phrase_index = analysis.phrases.partition_point(|p| p.start <= position);
            if phrase_index > 0 && position < analysis.phrases[phrase_index - 1].end {
                result.current_phrase = analysis.phrases[phrase_index - 1].label.clone();
            }
            if let Some(phrase) = analysis.phrases.get(phrase_index) {
                result.next_phrase = phrase.label.clone();
                if grid_index > 0 {
                    result.next_beats = Some(phrase.beat.saturating_sub(grid_index));
                }
            }
        }
        result
    }

    fn next(&self) -> String {
        match self.next_beats {
            Some(beats) => format!("{} · {beats}b", self.next_phrase),
            None => self.next_phrase.clone(),
        }
    }
}

fn label(value: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(10.))
        .line_height(px(12.))
        .flex_shrink_0()
        .text_color(TEXT_SECONDARY)
        .child(value.into())
}

fn metric(name: &'static str, value: String, size: f32, width: f32) -> Div {
    div()
        .flex()
        .flex_col()
        .w(px(width))
        .min_w_0()
        .flex_shrink_0()
        .child(label(name))
        .child(
            div()
                .text_size(px(size))
                .line_height(px(size + 3.))
                .flex_shrink_0()
                .font_weight(FontWeight::BOLD)
                .truncate()
                .child(value),
        )
}

fn beats(readout: &DeckReadout, large: bool) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(5.))
        .children((0..4).map(|i| {
            div()
                .w(px(if large { 24. } else { 14. }))
                .h(px(if large { 16. } else { 11. }))
                .bg(if readout.beat == Some(i) {
                    TEXT_PRIMARY
                } else {
                    BORDER
                })
        }))
}

fn master_deck(snapshot: &TelemetrySnapshot) -> Option<&DeckSnapshot> {
    snapshot.master_deck.and_then(|idx| {
        snapshot
            .decks
            .iter()
            .find(|d| d.index == idx && d.available)
    })
}

fn master_strip(snapshot: &TelemetrySnapshot, now: Instant) -> Div {
    let mut strip = div()
        .h(px(34.))
        .flex_shrink_0()
        .px(px(12.))
        .bg(BG_APP)
        .border_b_1()
        .border_color(BORDER)
        .flex()
        .items_center()
        .gap(px(14.))
        .child(label("MASTER"));
    if let Some(deck) = master_deck(snapshot) {
        let readout = DeckReadout::from_deck(deck, now);
        strip = strip
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(19.))
                    .child(format!("{}", deck.index + 1)),
            )
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::BOLD)
                    .w(px(76.))
                    .child(readout.bpm.clone()),
            )
            .child(label("BPM"))
            .child(beats(&readout, false))
            .child(label("Next"))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .truncate()
                    .child(readout.next()),
            );
    } else {
        strip = strip.child(div().text_color(TEXT_MUTED).child("No master observed"));
    }
    strip.child(div().flex_1()).child(label("Source time"))
}

fn deck_status(deck: &DeckSnapshot) -> &'static str {
    if !deck.available {
        "Deck unavailable"
    } else if !deck.loaded {
        "No track loaded"
    } else if deck.sample_at.is_none() {
        "Waiting for timing"
    } else if !timing_current(deck, Instant::now()) {
        "Timing stale / untracked"
    } else {
        match deck.analysis_state {
            AnalysisState::Unavailable => "Analysis unavailable",
            AnalysisState::Loading => "Loading analysis",
            AnalysisState::Partial => "Analysis partial",
            AnalysisState::Stale => "Analysis stale",
            AnalysisState::Ready => "",
        }
    }
}

struct TitleTooltip(String);

impl Render for TitleTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(BG_SURFACE)
            .border_1()
            .border_color(BORDER_STRONG)
            .p(px(5.))
            .text_size(px(12.))
            .child(self.0.clone())
    }
}

fn deck_title(deck: &DeckSnapshot, compact: bool, stack: bool) -> impl IntoElement {
    let title = if deck.track.title.is_empty() {
        if deck.loaded {
            "Unknown title".to_string()
        } else {
            "—".to_string()
        }
    } else {
        deck.track.title.clone()
    };
    let full = format!("{} · {}", title, deck.track.artist);
    let status = match deck_status(deck) {
        "" if deck.loaded && !deck.moving => "Position stationary",
        other => other,
    };
    div()
        .id(("track-title", deck.index))
        .when(!stack, |el| el.flex_1())
        .when(stack, |el| el.flex_shrink_0().max_w_full())
        .min_w_0()
        .flex()
        .flex_col()
        .tooltip(move |_, cx| cx.new(|_| TitleTooltip(full.clone())).into())
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(if compact { 13. } else { 15. }))
                .line_height(px(if compact { 16. } else { 18. }))
                .flex_shrink_0()
                .truncate()
                .child(title),
        )
        .when(!compact, |el| {
            el.child(
                div()
                    .flex()
                    .gap(px(6.))
                    .items_center()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(15.))
                            .flex_shrink_0()
                            .text_color(TEXT_SECONDARY)
                            .truncate()
                            .child(deck.track.artist.clone()),
                    )
                    .when(!status.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(px(10.))
                                .text_color(if status == "Position stationary" {
                                    TEXT_MUTED
                                } else {
                                    crate::ui::theme::ACCENT_AMBER
                                })
                                .truncate()
                                .child(status),
                        )
                    }),
            )
        })
}

fn deck_identity(
    deck: &DeckSnapshot,
    compact: bool,
    stack: bool,
    on_action: Action,
) -> impl IntoElement {
    let index = deck.index;
    div()
        .id(("deck-focus", deck.index))
        .w(px(if stack { 176. } else { 52. }))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .cursor_pointer()
        .hover(|s| s.text_color(ACCENT_CYAN))
        .on_click(move |_, window, cx| on_action(LiveAction::Focus(index), window, cx))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .font_weight(FontWeight::BOLD)
                .text_size(px(if compact { 13. } else { 15. }))
                .line_height(px(if compact { 16. } else { 17. }))
                .child(if stack {
                    format!("DECK {}", index + 1)
                } else {
                    format!("D{}", index + 1)
                })
                .when(compact && deck.is_master, |el| {
                    el.child(div().text_color(TEXT_PRIMARY).text_size(px(9.)).child("M"))
                }),
        )
        .when(!compact && deck.is_master, |el| {
            el.child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(9.))
                    .line_height(px(11.))
                    .child("MASTER"),
            )
        })
}

fn deck_header(
    deck: &DeckSnapshot,
    readout: &DeckReadout,
    compact: bool,
    narrow: bool,
    on_action: Action,
) -> Div {
    let status = deck_status(deck);
    let header = div()
        .h(px(if compact { 27. } else { 40. }))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(8.))
        .bg(BG_ELEVATED)
        .border_l(px(3.))
        .border_color(if deck.is_master {
            TEXT_PRIMARY
        } else {
            BG_ELEVATED
        })
        .child(deck_identity(deck, compact, false, on_action))
        .child(deck_title(deck, compact, false));
    if compact {
        header
            .child(
                div()
                    .w(px(66.))
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(15.))
                    .child(readout.bpm.clone()),
            )
            .child(
                div()
                    .w(px(66.))
                    .text_size(px(13.))
                    .child(readout.elapsed.clone()),
            )
            .child(
                div()
                    .w(px(if narrow { 100. } else { 160. }))
                    .truncate()
                    .text_size(px(11.))
                    .text_color(TEXT_SECONDARY)
                    .child(if readout.next_phrase != "—" || status.is_empty() {
                        if narrow {
                            readout.next_phrase.clone()
                        } else {
                            format!("{} → {}", readout.current_phrase, readout.next_phrase)
                        }
                    } else {
                        status.to_string()
                    }),
            )
            .child(
                div()
                    .w(px(29.))
                    .flex_shrink_0()
                    .text_size(px(12.))
                    .font_weight(FontWeight::BOLD)
                    .text_right()
                    .child(
                        readout
                            .next_beats
                            .map(|b| format!("{b}b"))
                            .unwrap_or_else(|| "—".into()),
                    ),
            )
    } else {
        header
            .child(metric("BPM", readout.bpm.clone(), 20., 82.))
            .child(metric("ELAPSED", readout.elapsed.clone(), 18., 91.))
            .child(metric("REMAIN ≈", readout.remaining.clone(), 18., 99.))
            .child(metric(
                "NEXT",
                readout.next(),
                14.,
                if narrow { 115. } else { 158. },
            ))
    }
}

fn stack_rail(
    deck: &DeckSnapshot,
    readout: &DeckReadout,
    compact: bool,
    height: f32,
    on_action: Action,
) -> Div {
    let tight = compact || height < 240.;
    let rail = div()
        .flex()
        .flex_col()
        .w(px(if tight { 166. } else { 196. }))
        .flex_shrink_0()
        .p(px(if tight { 5. } else { 8. }))
        .gap(px(if tight { 2. } else { 5. }))
        .bg(BG_HEADER)
        .border_l(px(3.))
        .border_color(if deck.is_master {
            TEXT_PRIMARY
        } else {
            BG_HEADER
        });
    if tight {
        // Four-deck and minimum-window rails use short fixed-height rows.
        // Keeping metadata out of flex growth avoids collapsing the artist line.
        rail.child(
            div()
                .h(px(17.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(3.))
                .child(deck_identity(deck, true, false, on_action))
                .child(deck_title(deck, true, false)),
        )
        .child(
            div()
                .h(px(20.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(17.))
                        .line_height(px(20.))
                        .font_weight(FontWeight::BOLD)
                        .child(readout.bpm.clone()),
                )
                .child(label(readout.pitch.clone())),
        )
        .child(
            div()
                .h(px(15.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(15.))
                        .child(readout.elapsed.clone()),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(15.))
                        .child(readout.remaining.clone()),
                ),
        )
        .child(
            div()
                .h(px(15.))
                .flex_shrink_0()
                .text_size(px(11.))
                .line_height(px(15.))
                .truncate()
                .child(
                    if readout.next_phrase != "—" || deck_status(deck).is_empty() {
                        readout.next()
                    } else {
                        deck_status(deck).to_string()
                    },
                ),
        )
        .when(height >= 145. && !deck.track.artist.is_empty(), |el| {
            el.child(
                div()
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .text_color(TEXT_SECONDARY)
                    .truncate()
                    .child(deck.track.artist.clone()),
            )
        })
    } else {
        rail.child(deck_identity(deck, false, true, on_action))
            .child(deck_title(deck, false, true))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(metric("BPM", readout.bpm.clone(), 24., 80.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .line_height(px(14.))
                            .text_color(TEXT_SECONDARY)
                            .child(readout.pitch.clone()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .justify_between()
                    .child(metric("Elapsed", readout.elapsed.clone(), 16., 70.))
                    .child(metric("Remain ≈", readout.remaining.clone(), 16., 77.)),
            )
            .child(metric("CURRENT", readout.current_phrase.clone(), 14., 168.))
            .child(metric("NEXT", readout.next(), 14., 168.))
    }
}

fn clock_rail(snapshot: &TelemetrySnapshot, short: bool, now: Instant) -> Div {
    let rail = div()
        .w(px(154.))
        .flex_shrink_0()
        .h_full()
        .bg(BG_HEADER)
        .border_l(px(3.))
        .border_color(TEXT_PRIMARY)
        .flex()
        .flex_col()
        .gap(px(if short { 5. } else { 12. }))
        .p(px(if short { 8. } else { 10. }))
        .child(label("MASTER SOURCE"));
    if let Some(deck) = master_deck(snapshot) {
        let readout = DeckReadout::from_deck(deck, now);
        rail.child(
            div()
                .text_size(px(if short { 20. } else { 24. }))
                .line_height(px(if short { 23. } else { 27. }))
                .flex_shrink_0()
                .font_weight(FontWeight::BOLD)
                .child(format!("Deck {}", deck.index + 1)),
        )
        .child(metric(
            "BPM",
            readout.bpm.clone(),
            if short { 27. } else { 32. },
            130.,
        ))
        .child(beats(&readout, true))
        .child(metric(
            "TRACK TIME",
            readout.elapsed.clone(),
            if short { 19. } else { 25. },
            130.,
        ))
        .child(metric(
            "REMAIN ≈",
            readout.remaining.clone(),
            if short { 19. } else { 25. },
            130.,
        ))
        .child(metric(
            "CURRENT PHRASE",
            readout.current_phrase.clone(),
            if short { 14. } else { 18. },
            130.,
        ))
        .child(metric(
            "NEXT PHRASE",
            readout.next_phrase.clone(),
            if short { 14. } else { 18. },
            130.,
        ))
        .child(
            div()
                .flex()
                .gap(px(5.))
                .items_center()
                .child(
                    div()
                        .text_size(px(36.))
                        .font_weight(FontWeight::BOLD)
                        .child(
                            readout
                                .next_beats
                                .map(|b| b.to_string())
                                .unwrap_or_else(|| "—".into()),
                        ),
                )
                .child(label("beats")),
        )
    } else {
        rail.child(
            div()
                .text_size(px(20.))
                .font_weight(FontWeight::BOLD)
                .child("No master"),
        )
    }
}

fn deck_lane(
    deck: &DeckSnapshot,
    state: &MonitorState,
    compact: bool,
    narrow: bool,
    height: f32,
    on_action: Action,
    now: Instant,
) -> Div {
    let readout = DeckReadout::from_deck(deck, now);
    let actual = source_position(deck, now);
    let inspection = state.inspecting[deck.index];
    let focus = inspection.or(actual).unwrap_or(0.);
    let rate = deck
        .playback_rate
        .filter(|r| r.is_finite() && *r > 0.0)
        .unwrap_or(1.);
    let viewport = Viewport::centered(focus, ZOOM_PRESETS[state.zoom_index], rate);
    let click = {
        let on_action = on_action.clone();
        let index = deck.index;
        Rc::new(move |position, window: &mut Window, cx: &mut App| {
            on_action(
                LiveAction::Inspect {
                    deck: index,
                    position,
                },
                window,
                cx,
            )
        }) as PlotClick
    };
    let on_zoom = {
        let on_action = on_action.clone();
        Rc::new(move |inward, window: &mut Window, cx: &mut App| {
            on_action(LiveAction::Zoom(inward), window, cx)
        })
    };
    let plots = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h(px(0.))
        .child(detail_plot(
            deck.analysis.clone(),
            state.mode,
            deck.analysis_state != AnalysisState::Stale,
            viewport,
            actual,
            inspection.is_some(),
            deck_status(deck).to_string(),
            click.clone(),
            on_zoom,
            click.clone(),
        ))
        .child(overview_plot(
            deck.analysis.clone(),
            state.mode,
            deck.analysis_state != AnalysisState::Stale,
            deck.analysis.as_ref().and_then(|a| a.duration),
            viewport,
            actual,
            state.overview[deck.index].clone(),
            if compact { 26. } else { 40. },
            click,
        ));
    let lane = div()
        .flex()
        .flex_1()
        .min_h(px(0.))
        .min_w_0()
        .border_b_1()
        .border_color(BORDER_STRONG)
        .overflow_hidden();
    if state.layout == MonitorLayout::Stack {
        lane.flex_row()
            .child(stack_rail(deck, &readout, compact, height, on_action))
            .child(plots)
    } else {
        lane.flex_col()
            .child(deck_header(deck, &readout, compact, narrow, on_action))
            .child(plots)
    }
}

pub fn render_live_view(
    snapshot: &TelemetrySnapshot,
    state: &MonitorState,
    window: &Window,
    on_action: Action,
) -> Div {
    let now = Instant::now();
    let indices = state.visible_indices(snapshot.decks_configured);
    let compact = indices.len() > 2;
    let lane_width = window.viewport_size().width
        - if state.layout == MonitorLayout::Clock {
            px(154.)
        } else {
            px(0.)
        };
    let narrow = lane_width < px(720.);
    let chrome = 34.
        + 27.
        + if window.viewport_size().width < px(880.) {
            30.
        } else {
            0.
        }
        + if state.layout != MonitorLayout::Clock {
            34.
        } else {
            0.
        }
        + if state.mode == WaveMode::ThreeBand {
            18.
        } else {
            0.
        }
        + if matches!(snapshot.connection, ConnectionState::Error { .. }) {
            26.
        } else {
            0.
        };
    let available_height = (window.viewport_size().height.as_f32() - chrome).max(0.);
    let height = available_height / indices.len().max(1) as f32;
    let lanes = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .min_w_0()
        .children(
            indices
                .into_iter()
                .filter_map(|index| snapshot.decks.iter().find(|d| d.index == index))
                .map(|deck| {
                    deck_lane(deck, state, compact, narrow, height, on_action.clone(), now)
                }),
        );
    let mut result = div()
        .flex()
        .flex_col()
        .size_full()
        .min_h(px(0.))
        .overflow_hidden()
        .bg(BG_APP);
    if let ConnectionState::Error { message, hint } = &snapshot.connection {
        let cb = on_action.clone();
        result = result.child(
            div()
                .id("source-fault")
                .h(px(26.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(8.))
                .bg(BG_HEADER)
                .text_size(px(11.))
                .text_color(ACCENT_RED)
                .cursor_pointer()
                .tooltip({
                    let message = format!("{}\n{}", message, hint.as_deref().unwrap_or(""));
                    move |_, cx| cx.new(|_| TitleTooltip(message.clone())).into()
                })
                .on_click(move |_, w, cx| cb(LiveAction::OpenSetup, w, cx))
                .child(div().truncate().child(message.clone()))
                .child(div().flex_1())
                .child("Setup →"),
        );
    }
    let legend = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(8.))
        .h(px(18.))
        .flex_shrink_0()
        .child(label(state.mode.label()));
    result = result.child(match state.mode {
        WaveMode::ThreeBand => legend
            .child(led_dot(gpui::rgb(THREE_BAND_LOW_COLOR), 6.))
            .child(label("Low"))
            .child(led_dot(gpui::rgb(THREE_BAND_MID_COLOR), 6.))
            .child(label("Mid"))
            .child(led_dot(gpui::rgb(THREE_BAND_HIGH_COLOR), 6.))
            .child(label("High"))
            .child(led_dot(gpui::rgb(THREE_BAND_OVERLAP_COLOR), 6.))
            .child(label("Low + mid")),
        WaveMode::Rgb => legend
            .child(led_dot(gpui::rgb(0xef4444), 6.))
            .child(label("Low"))
            .child(led_dot(gpui::rgb(0x22c55e), 6.))
            .child(label("Mid"))
            .child(led_dot(gpui::rgb(0x3b82f6), 6.))
            .child(label("High")),
        WaveMode::Mono => legend
            .child(led_dot(gpui::rgb(0xc6c6c6), 6.))
            .child(label("Amplitude")),
    });
    if state.layout == MonitorLayout::Clock {
        result.child(
            div()
                .flex()
                .flex_1()
                .min_h(px(0.))
                .child(clock_rail(snapshot, available_height < 455., now))
                .child(lanes),
        )
    } else {
        result.child(master_strip(snapshot, now)).child(lanes)
    }
}

/// Native fixture monitor uses the exact same read-only renderer as live mode.
pub struct FixtureMonitor {
    snapshot: TelemetrySnapshot,
    state: MonitorState,
    focus: FocusHandle,
}

impl FixtureMonitor {
    pub fn new(paths: Vec<PathBuf>, cx: &mut Context<Self>) -> Self {
        let decks: Vec<_> = paths
            .into_iter()
            .take(4)
            .enumerate()
            .map(|(index, path)| {
                if path == std::path::Path::new("--empty")
                    || path == std::path::Path::new("--unsupported")
                {
                    return DeckSnapshot {
                        index,
                        available: path == std::path::Path::new("--empty"),
                        connection_epoch: 1,
                        ..DeckSnapshot::default()
                    };
                }
                let analysis = Arc::new(load_track_analysis(&path));
                let position =
                    analysis.duration.unwrap_or(100.) * (if index % 2 == 0 { 0.52 } else { 0.44 });
                let bpm = analysis
                    .grid
                    .get(
                        analysis
                            .grid
                            .partition_point(|b| b.time <= position)
                            .saturating_sub(1),
                    )
                    .map(|b| b.bpm);
                DeckSnapshot {
                    index,
                    available: true,
                    loaded: true,
                    generation: 1,
                    connection_epoch: 1,
                    sample_at: Some(Instant::now()),
                    raw_position: Some(position),
                    measured_bpm: bpm,
                    original_bpm: bpm.unwrap_or(0.),
                    playback_rate: Some(1.),
                    track: crate::beatkeeper::TrackInfo {
                        title: path
                            .parent()
                            .and_then(|p| p.file_name())
                            .map(|name| name.to_string_lossy().to_string())
                            .unwrap_or_else(|| format!("Fixture {}", index + 1)),
                        artist: "Analysis fixture".into(),
                        album: String::new(),
                    },
                    analysis_state: analysis.state(),
                    analysis: Some(analysis),
                    ..DeckSnapshot::default()
                }
            })
            .collect();
        let count = decks.len();
        let decks_available = decks.iter().filter(|deck| deck.available).count();
        let mut decks = decks;
        let master_deck = [1, 0, 2, 3]
            .into_iter()
            .find(|&index| decks.get(index).is_some_and(|d| d.loaded && d.available));
        if let Some(index) = master_deck {
            decks[index].is_master = true;
        }
        let snapshot = TelemetrySnapshot {
            decks,
            decks_configured: count,
            decks_available,
            master_deck,
            connection: ConnectionState::Connected {
                version: "fixture".into(),
            },
            ..TelemetrySnapshot::default()
        };
        let mut state = MonitorState::default();
        state.visible_count = count.max(1);
        state.sync(&snapshot);
        Self {
            snapshot,
            state,
            focus: cx.focus_handle(),
        }
    }
}

impl Render for FixtureMonitor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if window.focused(cx).is_none() {
            self.focus.focus(window, cx);
        }
        // Static deterministic positions in fixture mode remain valid indefinitely.
        for deck in &mut self.snapshot.decks {
            if deck.loaded && deck.available {
                deck.sample_at = Some(Instant::now());
            }
        }
        let entity = cx.entity().downgrade();
        let action: Action = Rc::new(move |action, _, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.state.handle(action, &this.snapshot);
                cx.notify();
            });
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(BG_APP)
            .font_family(FONT_SANS)
            .text_color(TEXT_PRIMARY)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                let action = match event.keystroke.key.as_str() {
                    "+" | "=" => LiveAction::Zoom(true),
                    "-" => LiveAction::Zoom(false),
                    "f" => LiveAction::Follow,
                    _ => return,
                };
                this.state.handle(action, &this.snapshot);
                cx.notify();
            }))
            .child(
                div()
                    .h(px(34.))
                    .flex_shrink_0()
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .bg(BG_HEADER)
                    .border_b_1()
                    .border_color(BORDER)
                    .child(
                        div()
                            .text_size(px(12.))
                            .child("Analysis fixtures · local preview"),
                    )
                    .child(render_monitor_controls(
                        &self.state,
                        &self.snapshot,
                        false,
                        action.clone(),
                    )),
            )
            .child(div().flex_1().min_h(px(0.)).child(render_live_view(
                &self.snapshot,
                &self.state,
                window,
                action,
            )))
            .child(
                div()
                    .h(px(27.))
                    .flex_shrink_0()
                    .bg(BG_HEADER)
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .child(label("Fixture mode · no source or outputs")),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_subsets_cover_all_pairs_without_changing_configured_decks() {
        let snapshot = TelemetrySnapshot {
            decks_configured: 4,
            ..Default::default()
        };
        let mut state = MonitorState::default();
        let mut visited = std::collections::HashSet::new();
        for _ in 0..6 {
            visited.insert(state.visible_indices(snapshot.decks_configured));
            state.handle(LiveAction::CycleSubset, &snapshot);
        }
        assert_eq!(visited.len(), 6);
        assert!(visited.contains(&vec![0, 3]));
        state.handle(LiveAction::Focus(3), &snapshot);
        assert_eq!(state.visible_indices(4), vec![3]);
        state.handle(LiveAction::Focus(3), &snapshot);
        assert_eq!(state.visible_indices(4), vec![0, 1]);
    }

    #[test]
    fn track_generation_invalidates_inspection() {
        let mut snapshot = TelemetrySnapshot {
            decks_configured: 1,
            decks: vec![DeckSnapshot {
                index: 0,
                loaded: true,
                generation: 3,
                connection_epoch: 1,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut state = MonitorState::default();
        state.sync(&snapshot);
        state.handle(
            LiveAction::Inspect {
                deck: 0,
                position: 10.,
            },
            &snapshot,
        );
        assert!(state.inspecting());
        snapshot.decks[0].generation += 1;
        state.sync(&snapshot);
        assert!(!state.inspecting());
    }
}

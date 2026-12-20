use gpui::prelude::*;
use gpui::{div, px, relative, Div, ElementId, FontWeight, Rgba, SharedString, Stateful};

/// Const-friendly conversion from a `0xRRGGBB` hex literal to [`Rgba`] (matching `gpui::rgb`).
const fn rgb_const(hex: u32) -> Rgba {
    Rgba {
        r: ((hex >> 16) & 0xff) as f32 / 255.0,
        g: ((hex >> 8) & 0xff) as f32 / 255.0,
        b: (hex & 0xff) as f32 / 255.0,
        a: 1.0,
    }
}

/// Const-friendly conversion from a `0xRRGGBBAA` hex literal to [`Rgba`] (matching `gpui::rgba`).
const fn rgba_const(hex: u32) -> Rgba {
    Rgba {
        r: ((hex >> 24) & 0xff) as f32 / 255.0,
        g: ((hex >> 16) & 0xff) as f32 / 255.0,
        b: ((hex >> 8) & 0xff) as f32 / 255.0,
        a: (hex & 0xff) as f32 / 255.0,
    }
}

// --- Surface & neutral palette (anodized carbon pro-audio hardware) ---

/// Deep carbon-obsidian chassis backdrop (avoids harsh pure black).
pub const BG_PLOT: Rgba = rgb_const(0x0d0d0d);

pub const BG_APP: Rgba = rgb_const(0x171717);
/// Top transport bar and bottom telemetry status strip.
pub const BG_HEADER: Rgba = rgb_const(0x232323);
/// Machined faceplate surface for modules, deck bays, and rack units.
pub const BG_SURFACE: Rgba = rgb_const(0x232323);
/// Recessed well for inputs, inactive LED pads, and segmented trays.
pub const BG_ELEVATED: Rgba = rgb_const(0x2b2b2b);
/// Interactive hover surface.
pub const BG_HOVER: Rgba = rgb_const(0x383838);

/// Machined 1px seam border.
pub const BORDER: Rgba = rgb_const(0x383838);
/// Emphasized hairline for active/hovered interactive surfaces.
pub const BORDER_STRONG: Rgba = rgb_const(0x535353);

/// Primary glare-free off-white foreground (~14.7:1 on BG_SURFACE).
pub const TEXT_PRIMARY: Rgba = rgb_const(0xf0f0f0);
/// Secondary labels and artist metadata (~7.1:1 on BG_SURFACE).
pub const TEXT_SECONDARY: Rgba = rgb_const(0xbebebe);
/// Captions, placeholders, and timestamps (~4.6:1 on BG_SURFACE, AA compliant).
pub const TEXT_MUTED: Rgba = rgb_const(0xa0a0a0);

// --- Semantic hardware LED accent palette ---

/// Master deck, beat 1 downbeat, and warning indicator.
pub const ACCENT_AMBER: Rgba = rgb_const(0xe6b65c);
/// Subtle amber tint for master badges and downbeat accents.
pub const ACCENT_AMBER_DIM: Rgba = rgba_const(0xe6b65c22);

/// Beats 2-4, active selection, keyboard focus ring, and pitch telemetry.
pub const ACCENT_CYAN: Rgba = rgb_const(0x78b8f4);
/// Subtle cyan tint for active controls and selection fills.
pub const ACCENT_CYAN_DIM: Rgba = rgba_const(0x78b8f422);

/// Connected Rekordbox link and active output modules.
pub const ACCENT_GREEN: Rgba = rgb_const(0x79c992);
/// Subtle emerald tint for active status badges.
pub const ACCENT_GREEN_DIM: Rgba = rgba_const(0x79c99222);

/// Errors, fault states, and stop action.
pub const ACCENT_RED: Rgba = rgb_const(0xff6863);
/// Subtle rose tint for fault callouts.
pub const ACCENT_RED_DIM: Rgba = rgba_const(0xff686324);

/// Song structure phrase telemetry.
pub const ACCENT_VIOLET: Rgba = rgb_const(0xc084fc);
/// Subtle violet tint for phrase pills.
pub const ACCENT_VIOLET_DIM: Rgba = rgba_const(0xc084fc20);

// --- Typography ---

/// Tabular monospace font family for telemetry readouts, ports, and logs.
pub const FONT_SANS: &str = "Helvetica Neue";

pub const FONT_MONO: &str = "Menlo";

// --- Pure formatting & musical math helpers ---

/// Formats a playback time in seconds as `"M:SS.s"`.
///
/// Negative, `NaN`, and infinite values are formatted as `"0:00.0"`.
pub fn format_time(secs: f32) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return "0:00.0".to_string();
    }

    let total_tenths = ((secs as f64) * 10.0).round() as u64;
    let tenths = total_tenths % 10;
    let total_secs = total_tenths / 10;
    let minutes = total_secs / 60;
    let seconds = total_secs % 60;

    format!("{minutes}:{seconds:02}.{tenths}")
}

/// Computes the signed pitch percentage delta from `original_bpm` to `current_bpm`.
pub fn pitch_delta_percent(current_bpm: f32, original_bpm: f32) -> Option<f32> {
    if !current_bpm.is_finite()
        || !original_bpm.is_finite()
        || current_bpm <= 0.0
        || original_bpm <= 0.0
    {
        return None;
    }
    Some(((current_bpm - original_bpm) / original_bpm) * 100.0)
}

/// Formats the signed pitch percentage delta (`"+2.4%"`, `"-1.2%"`, `"0.0%"`).
pub fn format_pitch_delta(current_bpm: f32, original_bpm: f32) -> Option<String> {
    let pct = pitch_delta_percent(current_bpm, original_bpm)?;
    if pct.abs() < 0.05 {
        Some("0.0%".to_string())
    } else if pct > 0.0 {
        Some(format!("+{pct:.1}%"))
    } else {
        Some(format!("{pct:.1}%"))
    }
}

/// Returns the zero-based beat index within a 4-beat bar (`0..4`).
pub fn beat_index(beat: f32) -> usize {
    if !beat.is_finite() || beat < 0.0 {
        return 0;
    }
    (beat.floor().rem_euclid(4.0) as usize).min(3)
}

/// Returns the fractional phase within the current beat in `[0.0, 1.0)`.
pub fn beat_phase(beat: f32) -> f32 {
    if !beat.is_finite() || beat < 0.0 {
        return 0.0;
    }
    let phase = beat - beat.floor();
    if phase <= 0.0 || phase >= 1.0 {
        0.0
    } else {
        phase
    }
}

/// Returns the normalized progress across a 4-beat bar in `[0.0, 1.0)`.
pub fn bar_phase(beat: f32) -> f32 {
    if !beat.is_finite() || beat < 0.0 {
        return 0.0;
    }
    let pos = beat.rem_euclid(4.0) / 4.0;
    if pos.is_finite() {
        pos.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

// --- Reusable hardware-inspired UI primitives ---

/// Small circular LED indicator dot.
pub fn led_dot(color: Rgba, size_px: f32) -> Div {
    div()
        .w(px(size_px))
        .h(px(size_px))
        .rounded_full()
        .bg(color)
        .flex_shrink_0()
}

/// Compact hardware-style status pill with an LED indicator dot and label.
pub fn status_pill(label: impl Into<SharedString>, color: Rgba, bg: Rgba) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .px(px(8.))
        .py(px(3.))
        .rounded(px(1.))
        .bg(bg)
        .border_1()
        .border_color(color.alpha(0.32))
        .child(led_dot(color, 6.0))
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color)
                .whitespace_nowrap()
                .child(label.into()),
        )
}

/// Crisp micro-label for hardware panels and parameter groups.
pub fn section_label(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(10.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(TEXT_MUTED)
        .whitespace_nowrap()
        .child(text.into())
}

/// Center-zero pitch fader micro-meter (`-8% .. 0% .. +8%`), inspired by CDJ-3000 tempo indicators.
pub fn pitch_fader_meter(delta_pct: Option<f32>, width_px: f32) -> Div {
    let pct = delta_pct.unwrap_or(0.0).clamp(-8.0, 8.0);
    let half_ratio = (pct.abs() / 8.0).clamp(0.0, 1.0);
    let is_positive = pct > 0.05;
    let is_negative = pct < -0.05;

    div()
        .flex()
        .flex_row()
        .items_center()
        .w(px(width_px))
        .h(px(6.))
        .rounded(px(2.))
        .bg(BG_ELEVATED)
        .border_1()
        .border_color(BORDER)
        .overflow_hidden()
        .child(
            // Left half (negative pitch, fills right-to-left from center)
            div()
                .flex()
                .flex_row()
                .justify_end()
                .flex_1()
                .h_full()
                .when(is_negative, |el| {
                    el.child(div().h_full().w(relative(half_ratio)).bg(ACCENT_AMBER))
                }),
        )
        .child(
            // Center 0% detent tick
            div().w(px(1.)).h_full().bg(BORDER_STRONG).flex_shrink_0(),
        )
        .child(
            // Right half (positive pitch, fills left-to-right from center)
            div()
                .flex()
                .flex_row()
                .justify_start()
                .flex_1()
                .h_full()
                .when(is_positive, |el| {
                    el.child(div().h_full().w(relative(half_ratio)).bg(ACCENT_CYAN))
                }),
        )
}

/// Pill-shaped hardware toggle switch with a tactile sliding knob.
pub fn toggle_switch(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    let knob = div()
        .w(px(14.))
        .h(px(14.))
        .rounded_full()
        .bg(if on { TEXT_PRIMARY } else { TEXT_SECONDARY })
        .flex_shrink_0();

    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .w(px(36.))
        .h(px(20.))
        .p(px(2.))
        .rounded_full()
        .border_1()
        .cursor_pointer()
        .flex_shrink_0()
        .when(on, |el| {
            el.bg(ACCENT_GREEN)
                .border_color(ACCENT_GREEN)
                .justify_end()
                .hover(|s| s.bg(ACCENT_GREEN.alpha(0.85)))
        })
        .when(!on, |el| {
            el.bg(BG_ELEVATED)
                .border_color(BORDER_STRONG)
                .justify_start()
                .hover(|s| s.bg(BG_HOVER))
        })
        .child(knob)
}

/// Styled interactive button with primary (cyan) or secondary (dark hardware) emphasis.
pub fn action_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .h(px(28.))
        .px(px(11.))
        .rounded(px(1.))
        .border_1()
        .cursor_pointer()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .when(primary, |el| {
            el.bg(ACCENT_CYAN)
                .border_color(ACCENT_CYAN)
                .text_color(BG_APP)
                .hover(|s| s.bg(ACCENT_CYAN.alpha(0.88)))
        })
        .when(!primary, |el| {
            el.bg(BG_ELEVATED)
                .border_color(BORDER_STRONG)
                .text_color(TEXT_PRIMARY)
                .hover(|s| s.bg(BG_HOVER))
        })
        .child(label.into())
}

/// Compact hardware-styled button with subtle keycap shortcut hint (e.g. "Apply & Save  ⌘S").
pub fn action_button_with_hint(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    hint: &'static str,
    primary: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(28.))
        .px(px(11.))
        .rounded(px(1.))
        .border_1()
        .cursor_pointer()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .when(primary, |el| {
            el.bg(ACCENT_CYAN)
                .border_color(ACCENT_CYAN)
                .text_color(BG_APP)
                .hover(|s| s.bg(ACCENT_CYAN.alpha(0.88)))
        })
        .when(!primary, |el| {
            el.bg(BG_ELEVATED)
                .border_color(BORDER_STRONG)
                .text_color(TEXT_PRIMARY)
                .hover(|s| s.bg(BG_HOVER))
        })
        .child(label.into())
        .child(
            div()
                .font_family(FONT_MONO)
                .text_size(px(10.))
                .text_color(if primary {
                    BG_APP.alpha(0.7)
                } else {
                    TEXT_MUTED
                })
                .child(hint),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn const_colors_match_gpui_helpers() {
        assert_eq!(BG_APP, gpui::rgb(0x171717));
        assert_eq!(ACCENT_AMBER_DIM, gpui::rgba(0xe6b65c22));
    }

    #[test]
    fn format_time_handles_standard_and_edge_cases() {
        assert_eq!(format_time(0.0), "0:00.0");
        assert_eq!(format_time(5.24), "0:05.2");
        assert_eq!(format_time(65.76), "1:05.8");
        assert_eq!(format_time(59.96), "1:00.0");
        assert_eq!(format_time(-3.5), "0:00.0");
        assert_eq!(format_time(f32::NAN), "0:00.0");
        assert_eq!(format_time(f32::INFINITY), "0:00.0");
    }

    #[test]
    fn format_pitch_delta_handles_positive_negative_zero_and_invalid() {
        assert_eq!(format_pitch_delta(128.0, 128.0), Some("0.0%".to_string()));
        assert_eq!(
            format_pitch_delta(131.072, 128.0),
            Some("+2.4%".to_string())
        );
        assert_eq!(
            format_pitch_delta(126.464, 128.0),
            Some("-1.2%".to_string())
        );
        assert_eq!(format_pitch_delta(0.0, 128.0), None);
        assert_eq!(format_pitch_delta(128.0, 0.0), None);
        assert_eq!(format_pitch_delta(f32::NAN, 128.0), None);
    }

    #[test]
    fn beat_index_wraps_within_bar_and_guards_invalid() {
        assert_eq!(beat_index(0.0), 0);
        assert_eq!(beat_index(1.75), 1);
        assert_eq!(beat_index(3.99), 3);
        assert_eq!(beat_index(4.0), 0);
        assert_eq!(beat_index(7.2), 3);
        assert_eq!(beat_index(-1.0), 0);
        assert_eq!(beat_index(f32::NAN), 0);
    }

    #[test]
    fn beat_phase_extracts_fractional_part_and_guards_invalid() {
        assert!((beat_phase(2.25) - 0.25).abs() < 1e-5);
        assert!((beat_phase(0.75) - 0.75).abs() < 1e-5);
        assert_eq!(beat_phase(3.0), 0.0);
        assert_eq!(beat_phase(-0.5), 0.0);
        assert_eq!(beat_phase(f32::INFINITY), 0.0);
    }

    #[test]
    fn bar_phase_normalizes_four_beat_measure() {
        assert!((bar_phase(0.0) - 0.0).abs() < 1e-5);
        assert!((bar_phase(1.0) - 0.25).abs() < 1e-5);
        assert!((bar_phase(2.5) - 0.625).abs() < 1e-5);
        assert!((bar_phase(4.0) - 0.0).abs() < 1e-5);
        assert_eq!(bar_phase(-2.0), 0.0);
        assert_eq!(bar_phase(f32::NAN), 0.0);
    }
}

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    canvas, div, fill, linear_color_stop, linear_gradient, point, px, rgb, size, App, Bounds, Div,
    Pixels, Rgba, ShapedLine, SharedString, TextAlign, TextRun, Window,
};

use crate::analysis::{TrackAnalysis, WaveColumn, Waveform};
use crate::ui::theme::{ACCENT_CYAN, BG_PLOT, BORDER, BORDER_STRONG, TEXT_MUTED, TEXT_PRIMARY};

pub const NOW_FRACTION: f64 = 0.35;
const COLUMNS_PER_SECOND: f64 = 150.0;
pub const THREE_BAND_LOW_COLOR: u32 = 0x577ab5;
pub const THREE_BAND_MID_COLOR: u32 = 0xd4aa5c;
pub const THREE_BAND_HIGH_COLOR: u32 = 0xe0e3e5;
pub const THREE_BAND_OVERLAP_COLOR: u32 = 0xa17a43;

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum WaveMode {
    Rgb,
    ThreeBand,
    Mono,
}

impl WaveMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Rgb => "RGB",
            Self::ThreeBand => "3-band",
            Self::Mono => "Mono",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Rgb => Self::ThreeBand,
            Self::ThreeBand => Self::Mono,
            Self::Mono => Self::Rgb,
        }
    }

    fn waveform(self, analysis: &TrackAnalysis) -> &Waveform {
        match self {
            Self::Rgb => &analysis.rgb,
            Self::ThreeBand => &analysis.three_band,
            Self::Mono => &analysis.mono,
        }
    }
}

fn available_waveform(
    analysis: &TrackAnalysis,
    requested: WaveMode,
    detail: bool,
    use_band_envelope: bool,
) -> Option<(WaveMode, &[WaveColumn])> {
    // Prefer full detail in any available style before resorting to overview-only.
    let modes = [
        requested,
        WaveMode::Rgb,
        WaveMode::ThreeBand,
        WaveMode::Mono,
    ];
    for mode in modes {
        if mode == WaveMode::Mono && use_band_envelope {
            let bands = if detail {
                &analysis.three_band.detail
            } else {
                &analysis.three_band.overview
            };
            if !bands.is_empty() {
                return Some((mode, bands.as_ref()));
            }
        }
        let waveform = mode.waveform(analysis);
        let columns = if detail {
            waveform.detail.as_ref()
        } else {
            waveform.overview.as_ref()
        };
        if !columns.is_empty() {
            return Some((mode, columns));
        }
    }
    None
}

#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Viewport {
    pub start: f64,
    pub end: f64,
}

impl Viewport {
    pub fn centered(position: f64, zoom: f64, rate: f64) -> Self {
        let span = zoom * rate;
        Self {
            start: position - span * NOW_FRACTION,
            end: position + span * (1.0 - NOW_FRACTION),
        }
    }

    fn fraction(self, time: f64) -> f64 {
        (time - self.start) / (self.end - self.start)
    }

    fn time_at(self, fraction: f64) -> f64 {
        self.start + (self.end - self.start) * fraction
    }
}

/// Retain only one resolution/style per deck; a new analysis automatically replaces it.
#[derive(Default)]
pub struct OverviewCache {
    analysis: Option<Arc<TrackAnalysis>>,
    requested: Option<WaveMode>,
    count: usize,
    mode: Option<WaveMode>,
    use_band_envelope: bool,
    columns: Vec<PlotColumn>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct PlotColumn {
    wave: WaveColumn,
    rgb_core: u8,
    stacked_bands: bool,
}

pub type SharedOverviewCache = Rc<RefCell<OverviewCache>>;

impl OverviewCache {
    fn update(
        &mut self,
        analysis: &Arc<TrackAnalysis>,
        requested: WaveMode,
        count: usize,
        use_band_envelope: bool,
    ) {
        if self
            .analysis
            .as_ref()
            .is_some_and(|a| Arc::ptr_eq(a, analysis))
            && self.requested == Some(requested)
            && self.count == count
            && self.use_band_envelope == use_band_envelope
        {
            return;
        }
        self.analysis = Some(Arc::clone(analysis));
        self.requested = Some(requested);
        self.count = count;
        self.use_band_envelope = use_band_envelope;
        self.columns.clear();
        // Prefer the requested style, falling back to other available modes.
        let mono_bands = requested == WaveMode::Mono
            && use_band_envelope
            && (!analysis.three_band.detail.is_empty() || !analysis.three_band.overview.is_empty());
        let preferred = if mono_bands {
            &analysis.three_band
        } else {
            requested.waveform(analysis)
        };
        let selected = if !preferred.detail.is_empty() {
            Some((requested, preferred.detail.as_ref()))
        } else if !preferred.overview.is_empty() {
            Some((requested, preferred.overview.as_ref()))
        } else {
            available_waveform(analysis, requested, true, use_band_envelope)
                .or_else(|| available_waveform(analysis, requested, false, use_band_envelope))
        };
        let Some((mode, columns)) = selected else {
            self.mode = None;
            return;
        };
        // Dedicated previews retain the track-wide energy and band balance
        // that would be lost by choosing only detail peaks.
        let waveform = if mono_bands {
            &analysis.three_band
        } else {
            mode.waveform(analysis)
        };
        let native_preview =
            (mode != WaveMode::Mono || mono_bands) && !waveform.overview.is_empty();
        let columns = if native_preview {
            waveform.overview.as_ref()
        } else {
            columns
        };
        let stacked_bands = (mode == WaveMode::ThreeBand || mono_bands) && native_preview;
        let stack_scale = if stacked_bands {
            preview_stack_scale(columns)
        } else {
            255
        };
        let envelope =
            rgb_band_envelope(analysis, mode, columns, native_preview, use_band_envelope);
        let aggregation_mode = if stacked_bands {
            WaveMode::ThreeBand
        } else {
            mode
        };
        self.mode = Some(mode);
        self.columns.extend((0..count).map(|i| {
            let start = i as f64 * columns.len() as f64 / count as f64;
            let end = (i + 1) as f64 * columns.len() as f64 / count as f64;
            let mut plot = aggregate_column(
                columns,
                start,
                end,
                aggregation_mode,
                native_preview,
                envelope,
            );
            if stacked_bands {
                // PWV6 represents additive band magnitudes. Scale the sum
                // uniformly so even a loud track's peaks retain all bands.
                let scale = |value: u16| scale_preview_height(value, stack_scale);
                plot.wave = WaveColumn {
                    height: scale(band_sum(&plot.wave)),
                    red: scale(u16::from(plot.wave.red)),
                    green: scale(u16::from(plot.wave.red) + u16::from(plot.wave.green)),
                    blue: scale(band_sum(&plot.wave)),
                };
                plot.stacked_bands = true;
            }
            plot
        }));
    }
}

fn band_sum(column: &WaveColumn) -> u16 {
    u16::from(column.red) + u16::from(column.green) + u16::from(column.blue)
}

fn preview_stack_scale(columns: &[WaveColumn]) -> u16 {
    columns.iter().map(band_sum).max().unwrap_or(255).max(255)
}

fn scale_preview_height(value: u16, scale: u16) -> u8 {
    (f64::from(value) * 255. / f64::from(scale)).round() as u8
}

#[derive(Clone, Copy)]
struct BandEnvelope<'a> {
    columns: &'a [WaveColumn],
    preview_scale: Option<u16>,
}

impl BandEnvelope<'_> {
    fn height(self, index: usize) -> u8 {
        let column = &self.columns[index];
        self.preview_scale.map_or(column.height, |scale| {
            scale_preview_height(band_sum(column), scale)
        })
    }
}

fn rgb_band_envelope<'a>(
    analysis: &'a TrackAnalysis,
    mode: WaveMode,
    rgb_columns: &[WaveColumn],
    native_preview: bool,
    use_band_envelope: bool,
) -> Option<BandEnvelope<'a>> {
    if mode != WaveMode::Rgb || !use_band_envelope {
        return None;
    }
    let columns = if native_preview {
        &analysis.three_band.overview
    } else {
        &analysis.three_band.detail
    };
    // Both detail tags run at 150 columns/s, while both preview tags span the
    // entire track. Only combine matching, complete buffers. Older or partial
    // analyses still use their own RGB heights.
    if columns.is_empty() || columns.len() != rgb_columns.len() {
        return None;
    }
    Some(BandEnvelope {
        columns,
        preview_scale: native_preview.then(|| preview_stack_scale(columns)),
    })
}

fn aggregate_column(
    columns: &[WaveColumn],
    start: f64,
    end: f64,
    mode: WaveMode,
    native_preview: bool,
    envelope: Option<BandEnvelope<'_>>,
) -> PlotColumn {
    let first = (start.floor() as isize).clamp(0, columns.len() as isize) as usize;
    let last = (end.ceil() as isize).clamp(first as isize, columns.len() as isize) as usize;
    let mut result = WaveColumn::default();
    let mut energy = 0.;
    let mut sample_weight = 0.;
    let mut color_weight = 0.;
    let mut colors = [0.; 3];
    for (index, column) in columns[first..last].iter().enumerate() {
        if mode == WaveMode::ThreeBand {
            if native_preview {
                if band_sum(column) > band_sum(&result) {
                    result = *column;
                }
            } else {
                result.height = result.height.max(column.height);
                result.red = result.red.max(column.red);
                result.green = result.green.max(column.green);
                result.blue = result.blue.max(column.blue);
            }
        } else if mode == WaveMode::Rgb {
            let left = (first + index) as f64;
            let weight = (end.min(left + 1.) - start.max(left)).max(0.);
            if weight == 0. {
                continue;
            }
            // PWV5's five-bit height clips on loud masters. The aligned PWV7
            // band envelope retains dynamics, while PWV5 supplies the chroma.
            let height = envelope.map_or(column.height, |bands| bands.height(first + index));
            result.height = result.height.max(height);
            let core = f64::from(if native_preview {
                if column.height > 0 {
                    (f64::from(height) * f64::from(column.blue) / f64::from(column.height)).round()
                        as u8
                } else {
                    0
                }
            } else {
                height
            });
            energy += core * core * weight;
            sample_weight += weight;
            // Preserve short peaks while blending color according to the
            // amount of signal each sample actually contributes to this pixel.
            let amplitude_weight = f64::from(height) * weight;
            color_weight += amplitude_weight;
            let mut chroma = [column.red, column.green, column.blue];
            if chroma == [0; 3] && height > 0 {
                if let Some(envelope) = envelope {
                    let band = &envelope.columns[first + index];
                    let peak = f64::from(band.height);
                    if peak > 0. {
                        chroma = [band.red, band.green, band.blue]
                            .map(|value| (f64::from(value) * 255. / peak).round() as u8);
                    }
                }
            }
            for (sum, channel) in colors.iter_mut().zip(chroma) {
                *sum += f64::from(channel) * amplitude_weight;
            }
        } else if column.height > result.height {
            result = *column;
        }
    }
    let mut rgb_core = 0;
    if mode == WaveMode::Rgb && color_weight > 0. {
        // Preview channels are magnitudes; convert their ratios to chroma.
        // Detail PWV5 channels are already encoded RGB intensities.
        let divisor = if native_preview {
            colors.iter().copied().fold(0., f64::max) / 255.
        } else {
            color_weight
        };
        if divisor > 0. {
            let [red, green, blue] = colors.map(|sum| (sum / divisor).round() as u8);
            result.red = red;
            result.green = green;
            result.blue = blue;
        }
        let rms = (energy / sample_weight).sqrt();
        rgb_core = if native_preview {
            rms.round() as u8
        } else {
            // A narrow, brighter interior separates sustained energy from
            // transients, even when viewing individual detail samples.
            (rms * 0.78).round() as u8
        };
    }
    PlotColumn {
        wave: result,
        rgb_core: rgb_core.min(result.height),
        stacked_bands: false,
    }
}

fn paint_rect(window: &mut Window, x: f32, y: f32, w: f32, h: f32, color: Rgba) {
    if w > 0.0 && h > 0.0 {
        window.paint_quad(fill(
            Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
            color,
        ));
    }
}

fn shape_label(window: &Window, text: SharedString, color: Rgba, font_size: f32) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: window.text_style().font(),
        color: color.into(),
        ..Default::default()
    };
    window
        .text_system()
        .shape_line(text, px(font_size), &[run], None)
}

fn paint_label(
    window: &mut Window,
    cx: &mut App,
    label: &str,
    x: f32,
    y: f32,
    available: f32,
    color: Rgba,
    font_size: f32,
) {
    if available < font_size * 1.5 {
        return;
    }
    let line = shape_label(window, label.to_owned().into(), color, font_size);
    if line.width().as_f32() <= available {
        let _ = line.paint(
            point(px(x), px(y)),
            px(font_size + 2.0),
            TextAlign::Left,
            None,
            window,
            cx,
        );
    }
}

fn three_band_layers(column: WaveColumn) -> [(u8, Rgba); 3] {
    let mut bands = [(column.red, 1), (column.green, 2), (column.blue, 4)];
    bands.sort_by_key(|(height, _)| std::cmp::Reverse(*height));
    // Each nested layer represents all bands present at that height. High
    // frequencies lighten the overlap while leaving its relative height visible.
    let mut active = 0;
    bands.map(|(height, band)| {
        if height > 0 {
            active |= band;
        }
        let color = match active {
            1 => THREE_BAND_LOW_COLOR,
            2 => THREE_BAND_MID_COLOR,
            3 => THREE_BAND_OVERLAP_COLOR,
            4 => THREE_BAND_HIGH_COLOR,
            5 => 0xc6d0e0,
            6 => 0xe9dec8,
            _ => 0xe1d8c8,
        };
        (height, rgb(color))
    })
}

fn paint_column(
    window: &mut Window,
    plot: PlotColumn,
    mode: WaveMode,
    x: f32,
    center: f32,
    width: f32,
    max_half_height: f32,
) {
    let column = plot.wave;
    let mut draw = |height: u8, color: Rgba| {
        let h = height as f32 / 255.0 * max_half_height;
        paint_rect(window, x, center - h, width, h * 2., color);
    };
    match mode {
        WaveMode::Mono => draw(column.height, rgb(0xc6c6c6)),
        WaveMode::Rgb => {
            let color = Rgba {
                r: column.red as f32 / 255.0,
                g: column.green as f32 / 255.0,
                b: column.blue as f32 / 255.0,
                a: 1.0,
            };
            // Shade from a bright center to dimmer peaks continuously, keeping
            // signal energy visible without a hard rectangular interior.
            let half = f32::from(column.height) / 255. * max_half_height;
            if half > 0. && width > 0. {
                let inner = f32::from(plot.rgb_core) / f32::from(column.height) * 0.35;
                for (y, angle) in [(center - half, 0.), (center, 180.)] {
                    window.paint_quad(fill(
                        Bounds::new(point(px(x), px(y)), size(px(width), px(half))),
                        linear_gradient(
                            angle,
                            linear_color_stop(color.alpha(0.94), inner),
                            linear_color_stop(color.alpha(0.32), 1.),
                        ),
                    ));
                }
            }
        }
        WaveMode::ThreeBand => {
            if plot.stacked_bands {
                draw(column.blue, rgb(THREE_BAND_HIGH_COLOR));
                draw(column.green, rgb(THREE_BAND_MID_COLOR));
                draw(column.red, rgb(THREE_BAND_LOW_COLOR));
            } else {
                for (height, color) in three_band_layers(column) {
                    draw(height, color);
                }
            }
        }
    }
}

fn phrase_color(label: &str) -> Rgba {
    let lower = label.to_ascii_lowercase();
    if lower.starts_with("intro") || lower.starts_with("outro") {
        rgb(0x30373e)
    } else if lower.starts_with("bridge") || lower.starts_with("break") {
        rgb(0x44394d)
    } else if lower.starts_with("chorus") {
        rgb(0x504932)
    } else if lower.starts_with("up") {
        rgb(0x3b4b3b)
    } else if lower.starts_with("down") {
        rgb(0x3c4053)
    } else {
        rgb(0x39444b)
    }
}

fn paint_phrases(
    analysis: &TrackAnalysis,
    viewport: Viewport,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    labels: bool,
    source_position: Option<f64>,
    window: &mut Window,
    cx: &mut App,
) {
    let start_index = analysis
        .phrases
        .partition_point(|p| p.end <= viewport.start);
    for phrase in &analysis.phrases[start_index..] {
        if phrase.start >= viewport.end {
            break;
        }
        let left = viewport.fraction(phrase.start).clamp(0., 1.) as f32 * w;
        let right = viewport.fraction(phrase.end).clamp(0., 1.) as f32 * w;
        paint_rect(
            window,
            x + left,
            y,
            right - left,
            h,
            phrase_color(&phrase.label),
        );
        if source_position.is_some_and(|position| (phrase.start..phrase.end).contains(&position)) {
            paint_rect(
                window,
                x + left,
                y,
                right - left,
                h,
                TEXT_PRIMARY.alpha(0.11),
            );
        }
        paint_rect(window, x + left, y, 0.5, h, BORDER_STRONG);
        if labels {
            paint_label(
                window,
                cx,
                &phrase.label,
                x + left + 4.,
                y + 1.,
                right - left - 5.,
                TEXT_PRIMARY,
                11.,
            );
        }
    }
}

pub type PlotClick = Rc<dyn Fn(f64, &mut Window, &mut App)>;

fn plot_click(bounds: Bounds<Pixels>, x: Pixels, viewport: Viewport) -> Option<f64> {
    if bounds.size.width <= px(0.) {
        return None;
    }
    let frac = (x - bounds.origin.x).as_f32() as f64 / bounds.size.width.as_f32() as f64;
    Some(viewport.time_at(frac.clamp(0., 1.)).max(0.))
}

fn pixel_columns(w: f32, scale: f32) -> usize {
    (w * scale).ceil().clamp(1., 4096.) as usize
}

/// Draw a detailed track-time range and source playhead. The view is local
/// inspection; clicking or scrolling never commands the engine.
pub fn detail_plot(
    analysis: Option<Arc<TrackAnalysis>>,
    requested: WaveMode,
    use_band_envelope: bool,
    viewport: Viewport,
    source_position: Option<f64>,
    inspecting: bool,
    unavailable_label: String,
    on_click: PlotClick,
    on_zoom: Rc<dyn Fn(bool, &mut Window, &mut App)>,
    on_pan: PlotClick,
) -> Div {
    let measured = Rc::new(Cell::new(None));
    let canvas_bounds = Rc::clone(&measured);
    let plots = canvas(
        move |bounds, _, _| canvas_bounds.set(Some(bounds)),
        move |bounds, _, window, cx| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let band_h = 16.0f32.min(h * 0.25);
            let top_h = 15.0f32.min(h * 0.25);
            let wave_h = (h - band_h - top_h).max(0.);
            let center = y + top_h + wave_h * 0.5;
            paint_rect(window, x, center, w, 0.5, BORDER);
            let Some(analysis) = analysis else {
                paint_label(
                    window,
                    cx,
                    &unavailable_label,
                    x + 8.,
                    center - 7.,
                    w - 16.,
                    TEXT_MUTED,
                    12.,
                );
                return;
            };
            let first = analysis
                .grid
                .partition_point(|beat| beat.time < viewport.start);
            let bar_color = rgb(0xf6d986);
            let mut last_label_x = -50.;
            for (i, marker) in analysis.grid.iter().enumerate().skip(first) {
                if marker.time > viewport.end {
                    break;
                }
                let left = viewport.fraction(marker.time) as f32 * w;
                let is_downbeat = marker.number == 1;
                let min_spacing = if is_downbeat { 3. } else { 7. };
                let following = analysis
                    .grid
                    .get(i + 1)
                    .map(|b| b.time)
                    .unwrap_or(marker.time);
                let beat_width =
                    (viewport.fraction(following) - viewport.fraction(marker.time)) as f32 * w;
                if is_downbeat || beat_width > min_spacing {
                    paint_rect(
                        window,
                        x + left,
                        y + top_h,
                        if is_downbeat { 0.9 } else { 0.5 },
                        wave_h,
                        if is_downbeat { bar_color } else { BORDER },
                    );
                }
                if is_downbeat && left - last_label_x > 30. && top_h >= 12. {
                    paint_label(
                        window,
                        cx,
                        &format!("{}", i / 4 + 1),
                        x + left + 3.,
                        y + 1.,
                        w - left - 3.,
                        bar_color,
                        10.,
                    );
                    last_label_x = left;
                }
            }

            if let Some((mode, columns)) =
                available_waveform(&analysis, requested, true, use_band_envelope)
            {
                let envelope =
                    rgb_band_envelope(&analysis, mode, columns, false, use_band_envelope);
                let count = pixel_columns(w, window.scale_factor());
                let column_width = w / count as f32;
                for i in 0..count {
                    let start = viewport.time_at(i as f64 / count as f64) * COLUMNS_PER_SECOND;
                    let end = viewport.time_at((i + 1) as f64 / count as f64) * COLUMNS_PER_SECOND;
                    let col = aggregate_column(columns, start, end, mode, false, envelope);
                    paint_column(
                        window,
                        col,
                        mode,
                        x + i as f32 * column_width,
                        center,
                        column_width,
                        wave_h * 0.47,
                    );
                }
                if mode != requested {
                    paint_label(
                        window,
                        cx,
                        &format!("{} fallback", mode.label()),
                        x + 6.,
                        y + top_h + 2.,
                        w - 12.,
                        TEXT_MUTED,
                        10.,
                    );
                }
            } else {
                let message = if available_waveform(&analysis, requested, false, use_band_envelope)
                    .is_some()
                {
                    "Overview only · detail unavailable"
                } else {
                    "Waveform unavailable"
                };
                paint_label(
                    window,
                    cx,
                    message,
                    x + 8.,
                    center - 7.,
                    w - 16.,
                    TEXT_MUTED,
                    12.,
                );
            }

            if !inspecting {
                if let Some(source) = source_position {
                    let played = viewport.fraction(source).clamp(0., 1.) as f32 * w;
                    paint_rect(window, x, y + top_h, played, wave_h, BG_PLOT.alpha(0.22));
                }
            }
            paint_phrases(
                &analysis,
                viewport,
                x,
                y + h - band_h,
                w,
                band_h,
                band_h >= 12.,
                source_position,
                window,
                cx,
            );
            paint_rect(window, x, y + h - band_h, w, 0.5, BORDER);

            if let Some(source) = source_position {
                let fraction = viewport.fraction(source);
                if (0.0..=1.0).contains(&fraction) {
                    let left = x + fraction as f32 * w;
                    paint_rect(window, left - 0.5, y, 1., h, TEXT_PRIMARY);
                    let (badge_w, badge_h) = (28., 12.);
                    if top_h >= badge_h {
                        let badge_x = (left - badge_w * 0.5).clamp(x, (x + w - badge_w).max(x));
                        paint_rect(window, badge_x, y, badge_w, badge_h, TEXT_PRIMARY);
                        let _ = shape_label(window, "NOW".into(), BG_PLOT, 10.).paint(
                            point(px(badge_x), px(y)),
                            px(badge_h),
                            TextAlign::Center,
                            Some(px(badge_w)),
                            window,
                            cx,
                        );
                    }
                }
            }
            if inspecting {
                let left = x + NOW_FRACTION as f32 * w;
                paint_rect(window, left - 0.5, y, 1., h, ACCENT_CYAN);
                if top_h >= 12. && w > 150. {
                    let label = format!(
                        "Inspect {}",
                        crate::ui::theme::format_time(viewport.time_at(NOW_FRACTION) as f32)
                    );
                    paint_rect(window, left + 14., y, 88., 12., BG_PLOT);
                    paint_label(window, cx, &label, left + 17., y, 85., ACCENT_CYAN, 10.);
                }
            }
        },
    )
    .size_full();

    div()
        .flex_1()
        .min_h(px(0.))
        .min_w_0()
        .bg(BG_PLOT)
        .overflow_hidden()
        .cursor_pointer()
        .on_mouse_down(gpui::MouseButton::Left, move |event, window, cx| {
            if let Some(bounds) = measured.get() {
                if let Some(time) = plot_click(bounds, event.position.x, viewport) {
                    on_click(time, window, cx);
                }
            }
        })
        .on_scroll(move |event, window, cx| {
            let delta = event.delta.pixel_delta(px(16.));
            if delta.x.abs() > delta.y.abs() {
                let shift = delta.x.as_f32() as f64 / 200.0 * (viewport.end - viewport.start);
                on_pan((viewport.time_at(NOW_FRACTION) - shift).max(0.), window, cx);
            } else if delta.y != px(0.) {
                on_zoom(delta.y > px(0.), window, cx);
            }
            cx.stop_propagation();
        })
        .child(plots)
}

pub fn overview_plot(
    analysis: Option<Arc<TrackAnalysis>>,
    requested: WaveMode,
    use_band_envelope: bool,
    duration: Option<f64>,
    viewport: Viewport,
    source_position: Option<f64>,
    cache: SharedOverviewCache,
    height: f32,
    on_click: PlotClick,
) -> Div {
    let measured = Rc::new(Cell::new(None));
    let canvas_bounds = Rc::clone(&measured);
    let plots = canvas(
        move |bounds, _, _| canvas_bounds.set(Some(bounds)),
        move |bounds, _, window, cx| {
            let x = bounds.origin.x.as_f32();
            let y = bounds.origin.y.as_f32();
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            let Some(analysis) = analysis else {
                paint_label(
                    window,
                    cx,
                    "Overview unavailable",
                    x + 8.,
                    y + 3.,
                    w - 16.,
                    TEXT_MUTED,
                    11.,
                );
                return;
            };
            let count = pixel_columns(w, window.scale_factor());
            let column_width = w / count as f32;
            let wave_h = (h - 6.).max(0.);
            let center = y + wave_h * 0.5;
            let mut cache = cache.borrow_mut();
            cache.update(&analysis, requested, count, use_band_envelope);
            if let Some(mode) = cache.mode {
                for (i, &column) in cache.columns.iter().enumerate() {
                    paint_column(
                        window,
                        column,
                        mode,
                        x + i as f32 * column_width,
                        center,
                        column_width,
                        wave_h * 0.46,
                    );
                }
            } else {
                paint_label(
                    window,
                    cx,
                    "Overview unavailable",
                    x + 8.,
                    y + 3.,
                    w - 16.,
                    TEXT_MUTED,
                    11.,
                );
            }
            // A decoded preview is still useful when no trustworthy track
            // duration exists. Leave it unpositioned until seconds can be mapped.
            let Some(duration) = duration else {
                if let Some(mode) = cache.mode {
                    let caption = format!("{} preview · duration unavailable", mode.label());
                    paint_rect(window, x, y, w.min(205.), 14., BG_PLOT.alpha(0.84));
                    paint_label(
                        window,
                        cx,
                        &caption,
                        x + 4.,
                        y + 1.,
                        w - 8.,
                        TEXT_PRIMARY,
                        10.,
                    );
                }
                return;
            };
            let entire = Viewport {
                start: 0.,
                end: duration,
            };
            if let Some(mode) = cache.mode.filter(|mode| *mode != requested) {
                paint_rect(window, x, y, w.min(90.), 14., BG_PLOT.alpha(0.84));
                paint_label(
                    window,
                    cx,
                    &format!("{} fallback", mode.label()),
                    x + 4.,
                    y + 1.,
                    w - 8.,
                    TEXT_PRIMARY,
                    10.,
                );
            }
            paint_phrases(
                &analysis,
                entire,
                x,
                y + wave_h,
                w,
                h - wave_h,
                false,
                source_position,
                window,
                cx,
            );
            let left = entire.fraction(viewport.start).clamp(0., 1.) as f32 * w;
            let right = entire.fraction(viewport.end).clamp(0., 1.) as f32 * w;
            paint_rect(
                window,
                x + left,
                y,
                right - left,
                h,
                ACCENT_CYAN.alpha(0.10),
            );
            paint_rect(window, x + left, y, 1., h, ACCENT_CYAN);
            paint_rect(window, x + right - 1., y, 1., h, ACCENT_CYAN);
            if let Some(source) = source_position {
                let actual = entire.fraction(source).clamp(0., 1.) as f32 * w;
                paint_rect(window, x + actual - 0.5, y, 1., h, TEXT_PRIMARY);
            }
        },
    )
    .size_full();

    div()
        .h(px(height))
        .min_w_0()
        .flex_shrink_0()
        .bg(BG_PLOT)
        .border_t_1()
        .border_color(BORDER)
        .overflow_hidden()
        .when(duration.is_some(), |el| el.cursor_pointer())
        .on_mouse_down(gpui::MouseButton::Left, move |event, window, cx| {
            if let (Some(bounds), Some(duration)) = (measured.get(), duration) {
                if let Some(time) = plot_click(
                    bounds,
                    event.position.x,
                    Viewport {
                        start: 0.,
                        end: duration,
                    },
                ) {
                    on_click(time, window, cx);
                }
            }
        })
        .child(plots)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_has_sixty_five_percent_lookahead_at_playback_rate() {
        let range = Viewport::centered(50., 16., 1.25);
        assert_eq!(range.start, 43.);
        assert_eq!(range.end, 63.);
        assert!((range.fraction(50.) - NOW_FRACTION).abs() < 1e-9);
    }

    #[test]
    fn hit_testing_respects_canvas_origin_and_bounds() {
        let bounds = Bounds::new(point(px(196.), px(12.)), size(px(500.), px(20.)));
        let range = Viewport {
            start: 0.,
            end: 150.,
        };
        assert_eq!(plot_click(bounds, px(446.), range), Some(75.));
        assert_eq!(plot_click(bounds, px(700.), range), Some(150.));
        assert_eq!(plot_click(bounds, px(10.), range), Some(0.));
    }

    #[test]
    fn aggregation_preserves_peaks_and_independent_bands() {
        let columns = [
            WaveColumn {
                height: 20,
                red: 80,
                green: 12,
                blue: 1,
            },
            WaveColumn {
                height: 45,
                red: 10,
                green: 2,
                blue: 100,
            },
        ];
        let rgb = aggregate_column(&columns, 0., 2., WaveMode::Rgb, false, None);
        assert_eq!(rgb.wave.height, 45);
        assert_eq!(rgb.wave.red, 32);
        assert_eq!(rgb.wave.blue, 70);
        assert_eq!(rgb.rgb_core, 27);
        // A partial pixel uses the fractional contribution of each column.
        let fractional = aggregate_column(&columns, 0.25, 1.25, WaveMode::Rgb, false, None);
        assert_eq!(fractional.wave.red, 50);
        assert_eq!(fractional.rgb_core, 22);
        let bands = aggregate_column(&columns, 0., 2., WaveMode::ThreeBand, false, None).wave;
        assert_eq!(bands.red, 80);
        assert_eq!(bands.green, 12);
        assert_eq!(bands.blue, 100);
    }

    #[test]
    fn rgb_overview_uses_native_preview_and_high_band_core() {
        let mut analysis = TrackAnalysis::default();
        analysis.rgb.overview = Arc::from([WaveColumn {
            height: 120,
            red: 120,
            green: 60,
            blue: 30,
        }]);
        analysis.rgb.detail = Arc::from([WaveColumn {
            height: 250,
            red: 20,
            green: 255,
            blue: 100,
        }]);
        let analysis = Arc::new(analysis);
        let mut cache = OverviewCache::default();
        cache.update(&analysis, WaveMode::Rgb, 2, true);
        assert_eq!(
            cache.columns,
            vec![
                PlotColumn {
                    wave: WaveColumn {
                        height: 120,
                        red: 255,
                        green: 128,
                        blue: 64,
                    },
                    rgb_core: 30,
                    stacked_bands: false,
                };
                2
            ]
        );
        let detail = aggregate_column(&analysis.rgb.detail, 0., 1., WaveMode::Rgb, false, None);
        assert_eq!(detail.wave, analysis.rgb.detail[0]);
        assert_eq!(detail.rgb_core, 195);
        let outside = aggregate_column(&analysis.rgb.detail, -2., -1., WaveMode::Rgb, false, None);
        assert_eq!(outside, PlotColumn::default());
    }

    #[test]
    fn three_band_overview_uses_cumulative_preview_magnitudes() {
        let mut analysis = TrackAnalysis::default();
        analysis.three_band.overview = Arc::from([
            WaveColumn {
                height: 200,
                red: 200,
                green: 120,
                blue: 80,
            },
            WaveColumn {
                height: 100,
                red: 100,
                green: 40,
                blue: 20,
            },
        ]);
        analysis.three_band.detail = Arc::from([WaveColumn {
            height: 255,
            red: 1,
            green: 255,
            blue: 255,
        }]);
        let analysis = Arc::new(analysis);
        let mut cache = OverviewCache::default();
        cache.update(&analysis, WaveMode::ThreeBand, 2, true);
        assert!(cache.columns[0].stacked_bands);
        assert_eq!(cache.columns[0].wave.red, 128);
        assert_eq!(cache.columns[0].wave.green, 204);
        assert_eq!(cache.columns[0].wave.height, 255);
        assert_eq!(cache.columns[1].wave.height, 102);
        cache.update(&analysis, WaveMode::ThreeBand, 1, true);
        assert_eq!(cache.columns[0].wave.height, 255);
    }

    #[test]
    fn aligned_rgb_and_mono_share_the_three_band_geometry() {
        let mut analysis = TrackAnalysis::default();
        let rgb = [
            WaveColumn {
                height: 255,
                red: 255,
                green: 0,
                blue: 80,
            },
            WaveColumn {
                height: 255,
                red: 160,
                green: 40,
                blue: 255,
            },
            WaveColumn {
                height: 0,
                red: 10,
                green: 150,
                blue: 255,
            },
        ];
        let bands = [
            WaveColumn {
                height: 30,
                red: 30,
                green: 10,
                blue: 5,
            },
            WaveColumn {
                height: 210,
                red: 210,
                green: 180,
                blue: 40,
            },
            WaveColumn {
                height: 80,
                red: 20,
                green: 80,
                blue: 5,
            },
        ];
        analysis.rgb.detail = Arc::from(rgb);
        analysis.mono.detail = Arc::from(rgb);
        analysis.three_band.detail = Arc::from(bands);
        analysis.rgb.overview = Arc::from(rgb);
        analysis.three_band.overview = Arc::from(bands);
        let envelope = rgb_band_envelope(&analysis, WaveMode::Rgb, &rgb, false, true);
        for (start, end, expected) in [(0., 1., 30), (0.25, 1.25, 210), (2., 3., 80)] {
            for mode in [WaveMode::Rgb, WaveMode::Mono, WaveMode::ThreeBand] {
                let (_, columns) = available_waveform(&analysis, mode, true, true).unwrap();
                let source = if mode == WaveMode::Rgb {
                    envelope
                } else {
                    None
                };
                let pixel = aggregate_column(columns, start, end, mode, false, source);
                assert_eq!(pixel.wave.height, expected);
            }
        }
        let rgb_pixel = aggregate_column(&rgb, 2., 3., WaveMode::Rgb, false, envelope);
        assert_eq!(
            (
                rgb_pixel.wave.red,
                rgb_pixel.wave.green,
                rgb_pixel.wave.blue
            ),
            (10, 150, 255)
        );
        let mut black = rgb;
        black[2] = WaveColumn::default();
        let visible = aggregate_column(&black, 2., 3., WaveMode::Rgb, false, envelope);
        assert_eq!(visible.wave.height, 80);
        assert_eq!(visible.wave.green, 255);
        assert!(rgb_band_envelope(&analysis, WaveMode::Rgb, &rgb[..2], false, true).is_none());
        assert!(rgb_band_envelope(&analysis, WaveMode::Rgb, &rgb, false, false).is_none());
        let (_, stale_mono) = available_waveform(&analysis, WaveMode::Mono, true, false).unwrap();
        assert_eq!(stale_mono, &rgb);
        let analysis = Arc::new(analysis);
        let mut cache = OverviewCache::default();
        cache.update(&analysis, WaveMode::ThreeBand, 3, true);
        let heights = cache
            .columns
            .iter()
            .map(|column| column.wave.height)
            .collect::<Vec<_>>();
        for mode in [WaveMode::Rgb, WaveMode::Mono] {
            cache.update(&analysis, mode, 3, true);
            assert_eq!(
                cache
                    .columns
                    .iter()
                    .map(|column| column.wave.height)
                    .collect::<Vec<_>>(),
                heights
            );
        }
        cache.update(&analysis, WaveMode::Rgb, 3, false);
        assert_eq!(cache.columns[0].wave.height, 255);
    }

    #[test]
    fn three_band_layers_put_the_shortest_amplitude_on_top() {
        let colors = [rgb(0x577ab5), rgb(0xd4aa5c), rgb(0xe0e3e5)];
        let overlap = rgb(0xa17a43);
        let cool = rgb(0xc6d0e0);
        let warm = rgb(0xe9dec8);
        let all = rgb(0xe1d8c8);
        for (order, middle_color) in [
            ([0, 1, 2], overlap),
            ([0, 2, 1], cool),
            ([1, 0, 2], overlap),
            ([1, 2, 0], warm),
            ([2, 0, 1], cool),
            ([2, 1, 0], warm),
        ] {
            let mut levels = [0; 3];
            for (index, height) in order.into_iter().zip([220, 140, 60]) {
                levels[index] = height;
            }
            let layers = three_band_layers(WaveColumn {
                height: 220,
                red: levels[0],
                green: levels[1],
                blue: levels[2],
            });
            assert_eq!(
                layers,
                [(220, colors[order[0]]), (140, middle_color), (60, all)]
            );
        }

        let equal = three_band_layers(WaveColumn {
            height: 100,
            red: 100,
            green: 100,
            blue: 100,
        });
        assert_eq!(equal, [(100, colors[0]), (100, overlap), (100, all)]);

        let no_overlap = three_band_layers(WaveColumn {
            height: 180,
            red: 180,
            green: 0,
            blue: 60,
        });
        assert_eq!(no_overlap, [(180, colors[0]), (60, cool), (0, cool)]);
    }
}

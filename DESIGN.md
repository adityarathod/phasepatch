# Phasepatch design system

Phasepatch is a native macOS performance monitor. The accepted [design studies](docs/design-study) define the visual direction, with real analysis data rendered on GPUI canvases. Workspaces share a compact toolbar, stable navigation and persistent timing/source/output footer.

## Neutral carbon palette

| Role | Hex |
| --- | --- |
| Waveform plot | `#0D0D0D` |
| Workspace | `#171717` |
| Chrome and deck metadata | `#232323` |
| Control surfaces | `#2B2B2B` |
| Dividers / stronger seams | `#383838` / `#535353` |
| Primary / secondary / muted text | `#F0F0F0` / `#BEBEBE` / `#A0A0A0` |
| Selection/focus | `#78B8F4` |
| Verified local / warning / fault | `#79C992` / `#E6B65C` / `#FF6863` |

Helvetica Neue is the macOS root font. Use regular and medium at 11–12 px for labels and controls, 14–15 px for titles, and medium/bold 18–26 px for changing readings. Clock mode uses large master values. Menlo is reserved for logs, technical fields and addresses. Fixed recording fields keep changing digits aligned. Controls use thin seams, compact rectangular surfaces and semantic status colors. A white rail and MASTER label identify master ownership; blue indicates view selection and focus.

## Monitor

- Extended is the default, with full-width waveforms and compact metadata headers.
- Stack moves metadata into a 196 px left rail for each deck.
- Clock moves master readings into a 154 px global rail with all visible deck lanes on the right.
- Lanes keep fixed deck identities through master handovers. They compress for three or four decks. Track focus and visible pairs remain independent of the tracking config.
- Detail plots use a common wall-clock scale at the selected zoom, a NOW line at 35% and actual beatgrid timestamps. Full-track overviews highlight the detail viewport and current position. Inspecting shows a local position independently of source truth.
- All waveform modes share the seven-bit three-band amplitude envelope when the relevant analysis is available and aligned. RGB retains decoded PWV5 detail color and PWV4 preview color, with amplitude-weighted aggregation and a gradient from a brighter RMS-derived interior to dimmer peaks. Mono displays the same envelope in a single color. Missing, mismatched or stale companion data uses the mode's own decoded heights. Three-band uses low blue (`#577AB5`), mid amber (`#D4AA5C`) and high white (`#E0E3E5`). Each detail column is drawn from its largest band to its smallest, preserving the visible layers regardless of the dominant frequency. Low/mid overlap uses dark amber (`#A17A43`), and overlaps with high frequencies use lighter blended colors. Previews use cumulative low, mid and high magnitudes when available. Labeled phrase strips use restrained categorical fills. Missing, late and stale data have explicit labels.

## Operational workspaces

Patch presents fixed route rows and an inspector with a staged parameter form. Local activity and peer visibility use protocol-specific language. Setup groups source/profile, timing, update and app configuration, with deliberate apply and reconnect. History shows observed master transitions and Diagnostics preserves a compact technical console. Persistent source and timing health remain visible as operators navigate.

The macOS app uses the Phasepatch wordmark and a neutral carbon icon with a shared waveform and blue playhead. The executable and application support directory retain the legacy name for compatibility.

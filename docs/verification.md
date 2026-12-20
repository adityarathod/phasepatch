# Phasepatch implementation verification

Local verification on macOS Apple Silicon, December 19, 2026. The starting checkout included the uncommitted GPUI application. The old compiled release was copied to an isolated temporary directory before implementation. The baseline native monitor, outputs, settings and log workspaces were inspected with two loaded tracks in the memory-enabled Rekordbox copy.

## Build and functional checks

- Baseline `cargo test --locked`: 36 passed with permitted UDP loopback. Without loopback permission, the four socket-dependent OSC tests failed to bind.
- Final `cargo test --locked`: 69 passed, 1 opt-in benchmark ignored during the regular run. The benchmark passed when run explicitly. Tests exercise bounded and independent analysis decoding, shared asynchronous loads, missing/corrupt/late siblings, track generations, stale reads, transport boundaries and compensation, route validation, atomic config persistence and rollback, history, waveform geometry and protocol outputs.
- `python3 -m unittest discover -s tests -p 'test_resign_rekordbox.py' -v`: 3 passed at baseline and after implementation.
- `cargo build --release --locked`, `bash -n build_app.sh resign_rekordbox.sh`, `plutil -lint` and staged `codesign --verify --deep --strict` passed. The signed bundle launches, attaches to the actual memory-access copy, identifies build `7.2.20.0354` and uses the existing application support directory. Config and macOS offsets retained identical SHA-256 hashes across the normal app launch and stop/reconnect review.

### Analysis fixtures

The pinned `rekordcrate` demo analysis files decoded with the expected counts.

| Fixture | RGB / 3-band / mono detail columns | Beats | Phrases |
| --- | ---: | ---: | ---: |
| `P016/0000875E` | 25,866 | 368 | 19 |
| `P053/0001D21F` | 19,208 | 257 | 11 |

Tests also check raw RGB channel and height packing, three-band channel order, variable beatgrid timing, exact boundaries, shared immutable analysis references, Unicode/case-sensitive paths and corrupt waveform isolation.

### Live headless loopback comparison

The old and redesigned release binaries ran simultaneously using separate ephemeral localhost UDP ports and scratch configs, at the requested 120 Hz with two real decks. Both attached to Rekordbox Apple Silicon build `7.2.20.0354`. The source was played, paused, handed over from deck 1 to deck 2 and back, and seeked. A stationary run and a 60-second playback comparison captured outgoing OSC messages. All 36 observed message address/type contracts matched; counts of beat trigger packets, phrase/count-in and metadata packets matched, and raw source-time endpoints agreed. The redesigned analysis loading introduced a temporary original-BPM fallback, which was identified during this comparison and addressed by the original-BPM loading regression. A final 10-second stationary loopback run then produced exactly 126 packets in each binary, with equal argument types and per-address counts across all 33 observed addresses. Original BPM was emitted once per deck and master scope in both implementations. Median stationary RSS was 14,304 KiB baseline and 14,544 KiB final.

| `/master/time` metric | Baseline | Redesign |
| --- | ---: | ---: |
| Effective moving send rate | 97.94 Hz | 98.02 Hz |
| p50 send gap | 9.981 ms | 9.961 ms |
| p95 send gap | 14.118 ms | 14.039 ms |
| p99 send gap | 21.728 ms | 24.785 ms |
| Maximum gap | 50.651 ms | 57.831 ms |
| Median process RSS | 9,904 KiB | 10,016 KiB |

These measurements include both binaries and normal desktop activity. Both fell short of 120 Hz. The redesigned p95 gap was comparable, while the p99 and worst gap were higher. The native Setup view also reported roughly 95–100 Hz during visual review, with a sample p95 tracking tick duration of 0.46 ms. Application render cadence was not instrumented.

### Repeatable synthetic tracking benchmark

Run `cargo test --locked synthetic_two_deck_timing -- --ignored --nocapture` with loopback access. The debug benchmark exercises two moving synthetic decks, real analysis fixture loading, and OSC output, with 360 ticks per phase.

| Metric | Before analysis load | During load |
| --- | ---: | ---: |
| Effective rate | 99.5 Hz | 99.4 Hz |
| p50 tick work | 0.216 ms | 0.265 ms |
| p95 tick work | 0.728 ms | 0.977 ms |
| p99 tick work | 2.727 ms | 2.524 ms |
| p95 send gap | 18.637 ms | 19.632 ms |
| Missed intervals | 0 | 0 |

This standalone final run isolates the revised tracking loop's analysis load behavior. A run concurrent with release compilation measured 93.1 Hz during loading, illustrating scheduler/load variation. Original per-tick work durations were not instrumented in the old compiled binary.

### Native review

The GPUI fixture view displayed both fixture tracks in all three layouts and RGB, mono and three-band modes. The final build also distinguishes reattachment from the initial attachment in the history event label. Initial Stack rail overlap and Clock countdown clipping were corrected. The signed live app was then inspected at approximately 940 × 660, 740 × 520 and a large desktop window with two real tracks. Compact Stack and Clock metadata remained legible, including phrase countdown. An isolated fixture-only bundle with four populated or mixed empty/unavailable lanes also fit the compact Extended, Stack and Clock layouts. Single-deck focus fit the minimum window. The operator can zoom, inspect, follow and focus a single deck without changing the engine's configured two decks. Setup showed the attached exact build, measured versus configured tracking rate and missed intervals. Deliberate Stop cleared the deck frames immediately, Reconnect reattached and restored lanes, and History recorded the new observed attachment. Patch and Diagnostics remained accessible with tracking active.

### Remaining release verification

- Live macOS deck 3/4 memory offsets remain inferred. A separate three-lane native screenshot and the final overview-only preview screenshot were not captured. Validate separately before claiming four-deck compatibility for that build.
- Live remote Link synchronization, real lighting hardware reception, Windows builds and notarized distribution were not exercised in this environment. Local Link session commits/free-running, OSC and sACN loopback, and file/setlist compatibility were tested.
- Streaming analysis, corrupt files, same-title replacement, unload and reload are covered by repeatable synthetic tests. A full live streaming-library stress test and an instrumented 60 Hz render/resize/zoom performance comparison remain open.

### Three-band follow-up

A live comparison with Rekordbox exposed a frequency-channel rotation and fixed paint order. Raw PWV7 entries correlated most strongly with corresponding RGB low, mid and high channels in that order across the two fixtures and a sample of 50 local analysis files. The live example's first 13 seconds had average raw levels of 38.1 low, 58.2 mid and 5.9 high; mid was the largest band in 93.4% of those columns. PWV6 also uses that order and can contain values above 63, so both three-band tags share a 0–127 linear scale. The painter draws longest to shortest for detail and overview and shows low/mid overlap as dark amber. Regression tests exercise all six amplitude orders, equal heights, overlap, and preview values above 63. The independent analysis agrees with the measurement approach reported in [Beat Link issue 106](https://github.com/Deep-Symmetry/beat-link/issues/106).

The same track's RGB detail grouped into 1,200 peak-only preview buckets put 44.5% of the buckets above 90% full scale. Across 437 local PWV4 analyses, all three preview-band bytes were within 0–127. RGB overview now uses the dedicated PWV4 preview with correctly scaled band magnitudes, relative RGB intensity and a high-band interior, following the magnitude-based preview described in [Beat Link's WaveformPreview implementation](https://github.com/Deep-Symmetry/beat-link/blob/v0.6.1/src/main/java/org/deepsymmetry/beatlink/data/WaveformPreview.java). RGB detail retains PWV5 peaks with overlap- and amplitude-weighted color and a continuous gradient from a brighter RMS-derived interior to dimmer peaks. A direct native comparison on two loaded tracks confirmed the near-full-height RGB sections in the louder track and the falling cyan outro in the other. High-frequency overlap in three-band detail uses lighter blended colors so nested levels remain visible. The three-band overview stacks native PWV6 band heights with a single track-wide cumulative scale. Across 438 local PWV6 previews, the cumulative sum exceeded 127 in 0.79% of the columns and in 16.5% of the columns of the louder example, so a fixed 127 denominator would clip those peaks. Tests verify preview selection and scaling, partial-pixel aggregation, peak preservation, silence, and cumulative height normalization. The complete follow-up suite passed 73 tests with one opt-in benchmark ignored.

The subsequent comparison exposed clipping in the original RGB and mono heights. In the loud track's 88–96-second window, 57% of PWV5 samples were at their five-bit maximum of 31, whereas the aligned PWV7 maximum band varied from 10 to 111 on a seven-bit scale. All three detail tags contained exactly 26,821 samples at 150 samples/s. Phasepatch now uses the PWV7 envelope for RGB and mono detail and the cumulative PWV6 envelope for their aligned overview. RGB retains its PWV5/PWV4 colors, and older, stale or mismatched data uses the existing mode-specific height fallback. The mode legend remains the same height in each view. Regression tests compare the peak geometry across all three styles, including clipped RGB amplitudes, fractional pixel ranges, silent RGB heights with positive band amplitude, overview scaling and fallback. The suite passed 74 tests with one opt-in benchmark ignored.

## macOS-only distribution

The macOS offset profiles for 7.2.20, 7.2.18, 7.2.17 and 7.2.8 are embedded in the executable from the checked-in table. The 7.2.20 table matched the user's working local table byte-for-byte. A headless smoke test from a temporary working directory containing only `config` attached to the running Rekordbox memory-access copy, read both decks' metadata, BPM, position and beat, and observed advancing position on deck 1. The signed arm64 app also attached to build 7.2.20.0354, showed four built-in profiles and app-release-only update controls in Setup, and displayed both upstream and fork source links with the GPL notice in About. The bundled license and README matched the source files. The executable's linked libraries are all macOS system libraries. The operator's existing config and offsets file hashes were unchanged. The re-sign command resolves the script inside the bundle and regression tests verify shell escaping. The complete suite passed 77 Rust tests with one opt-in benchmark ignored, and all three signing-script tests passed.

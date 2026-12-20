# implementation plan

## 1. target product

Build Phasepatch, the native macOS performance monitor described in [PRODUCT.md](PRODUCT.md). Its primary user is a lighting or visuals operator who needs to see what the DJ is playing, anticipate musical changes and trust the timing and metadata supplied to downstream software.

The redesigned app has four workspaces.

| Workspace | Job |
| --- | --- |
| Monitor | Real-time deck waveforms, full-track overviews, tempo, phase, track position, phrase structure and master ownership. |
| Patch | Configure and inspect the signal routes feeding OSC, Ableton Link, sACN and file outputs. |
| History | Review observed master-track transitions and inspect the technical event log. |
| Setup | Configure Rekordbox attachment, tracking, offsets, latency compensation, updates and app preferences. |

The monitor is an observational tool. Waveform inspection is local to this app. The agreed product scope excludes cue authoring and execution. Additional input adapters, SMPTE output, remote control and arbitrary routing are future product decisions.

### visual references

These are the accepted design studies, generated using two real Rekordbox demo-track analysis files supplied with the pinned `rekordcrate` dependency. Track names, transport positions and connection states in the studies are illustrative. The images define composition, typography and color, while the actual native implementation supplies live data and interaction.

| Study | Intended use |
| --- | --- |
| [Typography, palette and waveform modes](docs/design-study/type-color.png) | Helvetica Neue, neutral carbon surfaces, semantic color, RGB and three-band rendering. |
| [Extended](docs/design-study/extended.png) | Default monitor. Full-width waveforms and compact metadata headers. |
| [Stack](docs/design-study/stack.png) | Alternative with a fixed metadata rail beside each deck. |
| [Clock](docs/design-study/clock.png) | Alternative for front-of-house glanceability and four-deck monitoring. |

The selected product name is **Phasepatch**, with the macOS application distributed as `Phasepatch.app`. The name combines musical phase and signal patching and accommodates future input sources beyond Rekordbox. Retain `rkbx_link` as the legacy executable identifier for compatibility. The archived mockups use the previous working name, and the native implementation will use Phasepatch.

## 2. baseline and delivery strategy

The current checkout already contains a substantial uncommitted native GUI implementation. Establish its behavior before changing it, and preserve the existing working tree. The app uses Rust, GPUI 0.3.0 and an engine worker thread. `main.rs` supports GUI launch and the `--headless` and `--cli` entry points.

1. Record the current build, supported offset profiles, config, GUI behavior, tests and macOS bundle behavior. Capture the live monitor, outputs, settings and logs as baseline screenshots.
2. Run `cargo test --locked` and the existing Python Rekordbox signing tests. Identify any baseline failures and environmental restrictions before attributing new failures to the redesign.
3. Establish a live or repeatable synthetic timing benchmark with two decks, configured outputs and the normal 120 Hz engine target. Record effective tick rate, tick-time percentiles, missed intervals, send gaps, memory use and GUI refresh rate. Capture the same metrics while loading tracks.
4. Use individually verifiable changesets for analysis/transport, renderer, monitor, patch/configuration, history/diagnostics and release packaging. Work on dependent interfaces sequentially, then parallelize views, parser tests and protocol diagnostics once the data contract is agreed.

The GUI must continue to use the same authoritative timing and output engine as the headless entry point. Existing config keys, OSC message contracts and file formats are compatibility requirements.

## 3. milestone 1 — track analysis and transport foundation

**Files** — `src/beatkeeper.rs`, `src/engine.rs`, `src/utils.rs`, `src/offsets.rs`, `src/beatkeeper_tests.rs`, `data/offsets-macos`, new `src/analysis.rs` (split further only if warranted).

### analysis decoding

- Extract track analysis from a Rekordbox deck's existing ANLZ path. Use `.DAT` for the beatgrid and available overview, `.EXT` for song structure and mono/RGB waveforms, and `.2EX` for modern three-band waveforms. Resolve sibling paths using path extensions and handle actual file casing.
- Reuse the pinned `rekordcrate` decoding for beatgrids and song structure. Add a bounded, validated tag decoder for waveform sections the dependency cannot represent correctly. Support these formats independently.

| Data | Tags | Interpretation |
| --- | --- | --- |
| Mono | `PWAV`, `PWV3` | Preview and 150-column/s detail. |
| RGB | `PWV4`, `PWV5` | Fixed-width color overview and 150-column/s detail. |
| Three-band | `PWV6`, `PWV7` | Overview and 150-column/s detail from `.2EX`, with low/mid/high values. |
| Beatgrid and phrases | `PQTZ`, `PSSI` | Actual beat timestamps and phrase boundaries. |

- Correct the verified RGB decoder mismatch. For each `PWV5` entry, interpret the two raw bytes as a big-endian `u16`, with red `(raw >> 13) & 7`, green `(raw >> 10) & 7`, blue `(raw >> 7) & 7`, and height `(raw >> 2) & 31`. Existing `rekordcrate` bitfield getters disagreed with this representation for every column in both tested fixtures.
- Check file/tag headers, entry sizes, lengths, counts and bounds before allocating or reading. Skip unknown tags, isolate a corrupt optional waveform from otherwise valid analysis, and handle malformed/unknown phrase variants without panics. Retain original Rekordbox phrase labels. Waveform-derived drop classification would be a separate feature.
- Keep independently valid analysis fields. Fall back from the selected waveform mode to another available mode, then to overview-only or an explicit unavailable state. Derive an approximate duration from detail column count divided by 150 when precise duration is unavailable. Keep phrase/grid detail independent of waveform availability.

### loading and caching

The current slow update in `BeatKeeper::update` reads and parses analysis synchronously. Move disk access and decoding to a bounded worker, including the existing beatgrid and song-structure loading where safe.

- Use an immutable, shared `Arc<TrackAnalysis>` for decoded grid, phrase regions, optional waveform arrays, duration and readiness. Preserve one authoritative analysis representation for timing and monitor rendering wherever practical.
- Deduplicate loads for decks using the same normalized analysis path. Cache by path plus file signature/revision, with bounded memory and eviction. Publish references to analysis rather than copying arrays into each high-frequency snapshot.
- Give each deck load a generation and each attachment a connection epoch. Increment or invalidate them on track changes, ejects, path replacement, reconnect and profile changes. Match completed jobs against the current path, generation and epoch before publishing, including tracks with identical titles.
- Watch parent directories for `.DAT`, `.EXT` and `.2EX` create/replace/update events. Match every affected deck and keep shared watches alive while needed. Retry incomplete streaming analysis with bounded/coalesced jobs. Preserve independently valid data during partial reanalysis and explicitly identify stale data for the same track generation.
- Keep waveform decoding optional for headless consumers. Apply new analysis on the engine thread at a well-defined snapshot boundary. Avoid disk I/O, expensive parsing and unbounded work in the time-critical tick.

### transport contract

Extend `DeckSnapshot` and the engine's publication contract to carry configured and available deck counts, connected profile/build information, track generation, source sample timestamp, valid raw position, compensated output position, true beatgrid/phrase data and analysis readiness. Represent missing values with explicit validity or optionals. The existing fallback 120 BPM and zero beat must not be presented as measurements in the UI.

- Keep raw track position distinct from the delay-compensated timing used by output modules. Currently `beatkeeper.rs` applies `offset_samples` to beat/phrase reads while the exported `/time` and GUI time are raw. Preserve the legacy output semantics. Default the viewer to source time and derive its beatgrid/phrase overlays from that same source time. Expose signed output offset separately in the status bar and Setup.
- Derive beat phase and phrase boundaries from actual beatgrid timestamps, including changes in tempo, track start/end and exact boundary crossings. Use indexed/binary searches for the active beat/phrase and visible ranges. Verify the existing sample-position time base against supported builds before generalizing it.
- Keep master ownership and the corresponding deck frame consistent in the published snapshot. Maintain fixed deck identities across handovers. Validate master index against available decks as well as configured decks.
- Detect seek/loop/backward jumps, replacement, stationary transport and stale reads from actual telemetry. Distinguish observed movement from an explicit transport or on-air flag. Snap the viewer to discontinuities and prevent interpolation across them. Preserve existing protocol trigger behavior unless a separately tested correctness fix is made.
- Preserve `keeper.keep_warm` output and CPU behavior. Mark nonmaster timing untracked/stale when disabled, and allow the operator to enable continuous tracking in Setup. Keep the GUI redraw clock independent of the engine's sample cadence.

**Milestone gate** — Decode both bundled demo tracks, including 25,866 and 19,208 RGB and three-band detail columns. Verify their beatgrids and phrase regions against known fixture data. Two decks loading the same track share analysis, missing/late/corrupt files recover without old-track data appearing, and analysis jobs do not stall the timing loop. Existing OSC, file and headless regressions pass.

Technical references — [ANLZ analysis format](https://djl-analysis.deepsymmetry.org/rekordbox-export-analysis/anlz.html), [Kaitai tag definitions](https://github.com/Deep-Symmetry/crate-digger/blob/main/src/main/kaitai/rekordbox_anlz.ksy), [ShowKontrol waveform viewer](https://manual.showkontrol.com/manual/screens).

## 4. milestone 2 — native design system and waveform renderer

**Files** — `src/ui/theme.rs`, `src/ui/text_input.rs`, `src/ui/mod.rs`, new `src/ui/waveform_view.rs`, `src/main.rs`.

### typography and color

Use Helvetica Neue as the root UI family on macOS, regular/medium for controls and metadata, and medium/bold for core readings. Both Helvetica and Helvetica Neue have naturally equal-width decimal digits. Use fixed alignment/field widths for changing BPM/time and true tabular figures for any fallback family. Keep Menlo for code, IP addresses and technical logs. Use available system sans/fallback fonts on other platforms and verify localized metadata fallback.

| Role | Value |
| --- | --- |
| Waveform plot | `#0D0D0D` |
| Workspace | `#171717` |
| Chrome and deck metadata | `#232323` |
| Control surfaces | `#2B2B2B` |
| Dividers / stronger seams | `#383838` / `#535353` |
| Primary / secondary / muted text | `#F0F0F0` / `#BEBEBE` / `#A0A0A0` |
| Focus or selection | `#78B8F4` |
| Verified local state / warning / fault | `#79C992` / `#E6B65C` / `#FF6863` |

Use 11–12 px labels and toolbar text, 14–15 px track titles, approximately 18–26 px temporal data and up to 32–40 px critical clock/count-in data in Clock mode. Controls use a compact, rectilinear geometry and thin seams. Master identity uses a text label and white rail, with blue reserved for selection/focus. Distinguish phrase types with restrained labeled strips, and use the actual frequency colors from the analysis data for the plots. Ensure the 3-band style has a documented low/mid/high legend and visually check its scaling against real tracks.

The reference palette's primary and secondary text on `#232323` measured approximately 13.8:1 and 8.5:1 contrast, respectively. Check all remaining control, hover, selected, disabled, fault and phrase states at their actual sizes. Preserve readable metadata on Retina displays and at the minimum window dimensions.

### waveform rendering

- Use GPUI 0.3's canvas and paint primitives to draw clipped detail and overview plots. Compute geometry from actual canvas bounds, respecting logical/physical pixel scaling. Draw aggregated peak-preserving columns (or equivalent batched geometry) for visible data. Keep overview/cache work keyed by analysis generation, resolution and waveform mode. Avoid a UI element per audio sample and avoid performing I/O or cloning waveform buffers during paint.
- Draw the active window around a fixed NOW line approximately 35% from the left. The additional lookahead prioritizes the lighting operator's next musical transition. Link zoom presets at 8, 16, 32 and 64 seconds. Use a common wall-clock scale across all stacked lanes. Project track-time offsets using the actual playback rate when valid, so pitch changes compare in real time; provide explicit independent track-time overviews.
- Draw real beat markers and stronger downbeats, suppress crowding at broad zoom, label the phrase intervals, and show the entire track with its current position and highlighted detail viewport. Include the approximate remaining-time indicator only when an analysis-derived duration is available.
- Keep fast transport snapshots compact. Render at the display cadence, targeting smooth 60 Hz animation when practical. Interpolate only between recent valid observations where motion is confirmed, with a bounded extrapolation horizon and a lower-rate fallback if necessary. Force an immediate repaint for a new analysis generation or source state even when the deck is stationary.
- Support read-only detail panning, overview-click inspection, wheel/keyboard zoom, a clear INSPECT state and Return to Live/Follow. Keep the actual source truth visible while inspecting another position. Refresh the viewport when the loaded track changes.

**Milestone gate** — A native GPUI fixture view displays both known analysis tracks in RGB, 3-band and mono, with correct peak/window/beat/phrase alignment, explicit fallback states and tested overview hit-testing. Verify that resizing and zooming operate on cached data and never perturb engine configuration or output timing.

Visual references — [Serato macOS font](https://support.serato.com/hc/en-us/articles/213498807-KNOWN-ISSUE-Font-display-issues-in-Serato-DJ-Pro), [Serato display modes](https://support.serato.com/hc/en-us/articles/225122768-Display-Modes), [Serato waveform display](https://support.serato.com/hc/en-us/articles/224969307-Main-Waveform-Display), [Serato display preferences](https://support.serato.com/hc/en-us/articles/223364427-Library-Display).

## 5. milestone 3 — the monitor workspace

**Files** — `src/ui/app_view.rs`, `src/ui/live_view.rs` (replace or rename as `monitor_view.rs`), `src/ui/waveform_view.rs`, `src/ui/theme.rs`, `src/ui/mod.rs`, `src/main.rs`.

Keep the native macOS title bar and current 940 × 660 default window, with the existing 740 × 520 minimum. Build the new shell using approximately a 34 px main toolbar, 34 px compact master/transport strip where appropriate, and a 27 px persistent status footer. Reuse the configuration, engine handle and view routing already owned by `RkbxApp`.

| Layout | Structure at 940 × 660 |
| --- | --- |
| Extended (default) | Full-width lanes. Each has a compact 40 px deck header, zoomed waveform and 40 px overview at two decks. For compact three/four-deck mode, use approximately 27 px headers and 26 px overviews to preserve plot space. |
| Stack | Approximately 196 px fixed left rail containing the deck, title, artist, BPM/pitch, elapsed/remaining and phrase countdown. Waveforms use the remaining width. Scale the metadata organization down for compact lane heights. |
| Clock | Approximately 154 px global master rail containing BPM, beat, elapsed/remaining and current/next phrase. All deck lanes remain visible to the right. Reallocate the horizontal master-strip area to the lanes. |

Build the layouts on one shared deck header, metadata representation, detail renderer and overview renderer. Keep the topology stable across master change, source loss, empty decks and long track titles. Preserve maximum space for the waveform surface and avoid scrolling the live deck lanes out of view.

- Provide mode, visible decks, zoom, waveform style, follow/inspect and focus state in a dedicated UI-only `MonitorState`. Display mode and visible-deck count must never change `keeper.decks`. Support one, two, three and four configured decks, and make the visible pair selectable when more than two are configured. Keep master ownership visible globally when its deck is outside the chosen subset. Track focus is distinct from the actual Rekordbox master.
- Integrate source state/version and the Monitor/Patch/History navigation in the compact toolbar. Move explicit start/stop/reconnect and detailed source configuration into the source status control and Setup. Maintain an accessible recovery path from Monitor without destroying the operator's view.
- Include output state, signed delay compensation and configured versus observed tracking rate in the persistent footer (compact mode may move secondary values into an inspector). Expose other destination details in Patch. Keep timing and source health visible across the other workspaces.
- Support keyboard navigation and existing accelerators (`⌘1` Monitor, `⌘2` Patch, `⌘3` Setup, `⌘4` History, `⌘S` apply, `⌘R` reconnect). Add `+`/`−` zoom and a Follow shortcut when Monitor owns keyboard focus. Protect text-input behavior. Persist view preferences separately from the live transport config with backwards-compatible defaults.
- Render source searching, attachment fault, unknown master, unavailable analysis, late streaming analysis, stale read, unloaded deck and unsupported deck states explicitly. Preserve stable lane geometry, accessible labels and meaningful tooltips for truncated names. Avoid fake readings when a source or feature is unavailable.

**Milestone gate** — Capture the native monitor in Extended, Stack and Clock at 940 × 660 and compare against the archived design studies. Verify 740 × 520 and 1400 × 900, 1–4 configured decks, focus/restore and all view modes, long/Unicode titles, missing analysis, master handover and explicit inspect/follow. At the minimum size, prioritize source/master/plot and move noncritical controls to a compact menu instead of clipping. View changes have no network or tracking side effects.

## 6. milestone 4 — patch, setup and diagnostics

**Files** — `src/ui/outputs_view.rs`, `src/ui/settings_view.rs`, `src/ui/app_view.rs`, `src/ui/text_input.rs`, `src/ui/theme.rs`, `src/engine.rs`, `src/config.rs`, `src/outputmodules.rs`, `src/outputmodules/{osc,abletonlink,sacn,file,setlist}.rs`.

### patch and setup

- Migrate Outputs to Patch. Present a flat table of fixed routing relationships with protocol, source scope, endpoint/path, enabled state, local status and error/activity information. Select a row to open the existing protocol parameters in an inspector. Reuse `OutputsFormState`, `SettingsFormState` and their serialization responsibilities. Preserve every existing output and its configuration, including master/deck OSC scopes, address, throttle, phrase format, subdivisions/triggers, Link, sACN channels and file destinations.
- Migrate Settings to Setup using the same visual system. Identify actual supported offset profile/build, desired deck count (fix the current form coercion of 1/3 decks to 2), tracking frequency, keep-warm, delay compensation, app data/log settings, offsets/update controls and permissions troubleshooting. Preserve all current form operations, keyboard shortcuts and external config edits.
- Represent committed config separately from draft form state. Validate before applying (ranges, finite timing values, endpoint/port syntax and positive subdivisions, sACN target/priority/universe/channel constraints). Preserve unknown keys and existing user config on round-trip. A live output toggle must persist only that deliberate committed change. Associate engine requests with results, distinguish saved and applied state, and report errors accurately.
- Apply only the changed settings. Show which changes restart an output or reconnect the source before an operator applies them. For module replacement, validate the candidate and recover the prior instance/configuration if initialization fails where resources permit. Use atomic file replacement and retain the actually committed runtime state when an apply or write fails. Keep other modules and monitoring running during isolated failures.

### meaningful health information

`ModuleStatus.active` currently indicates that a local module instance exists. Replace the ambiguous presentation with typed local initialization/activity/error states and protocol-specific measurements. Maintain the distinction between configured state, local successful transmission/write, peer visibility and confirmed receipt.

- Add cheap, bounded module health counters and timestamps for local sends/writes, last error and last successful activity. Surface real OSC errors, sACN send errors (currently discarded), file/setlist write failures and Ableton Link peer count. Report UDP receipt as unverified unless acknowledgement is available, and avoid interpreting Link peer count alone as remote synchronization.
- Maintain explicit statuses for no source, searching/reconnecting, attached before first valid sample, valid/stale data, no master and unavailable analysis. Report the underlying version/offset/permission problem with an actionable hint. Keep configuration and actual measured Hz separate. Collect sample age, tick durations and missed intervals without expensive work or log spam in the hot loop.
- Deliberate stop, reconnect and source-loss transitions must clear/invalidate the local view rather than retaining stale active readings. Test and document current exporter-specific behavior on those transitions, including Link's free-running state. Preserve existing OSC address/type/trigger/metadata semantics and file/setlist formats. Any intentional downstream behavior change requires a separate compatibility decision and packet-level tests.

**Milestone gate** — All existing configuration fields remain available. Invalid config and failed output initialization are visible, recoverable and cannot silently overwrite unrelated drafts or disable a healthy route. Local status reflects observed activity, including source loss and no Link peers. Actual outgoing packets and file contents match the legacy contracts.

## 7. milestone 5 — history and operational readiness

**Files** — `src/engine.rs`, `src/beatkeeper.rs`, `src/log.rs`, `src/ui/logs_view.rs`, new `src/ui/history_view.rs`, `src/ui/app_view.rs`.

- Record observed master-track and master-deck transitions using the authoritative track generation and timestamp. Display a chronological table with time, deck, track, artist and transition kind. Keep a bounded session history independently of the setlist output toggle. Label these as observed master tracks, since the engine has no verified on-air signal. Suppress duplicate records caused by hot reload or repeated metadata; handle reconnects and reloads explicitly.
- Preserve the existing setlist exporter, append/resume behavior and separator/timestamp format. Provide access to the written file for the operator when enabled. Session history can be exported separately without changing existing downstream file formats.
- Include the current technical Logs view as a distinct Diagnostics subview, with filters, copy and clear. Present actionable source, analysis and output events using their actual timestamps, causes and affected decks/routes. Redact license keys and sensitive request parameters from diagnostics and copied output.
- Protect live operation with staged configuration edits and deliberate Apply/Stop/Reconnect actions. Monitor state remains easily accessible when inspecting other workspaces. Test repeated navigation while timing and outputs are active.

**Milestone gate** — History matches known master transitions, no duplicate history entries appear from redraw/reanalysis/hot reload, existing exported setlists are compatible, and operators can locate and understand a connection/analysis/output fault without breaking the ongoing show.

## 8. milestone 6 — identity, distribution and documentation

**Files** — `build_app.sh`, `src/main.rs`, `src/engine.rs`, `Cargo.toml`, `assets/AppIcon.png`, `README.md`, `MACOS_SETUP.md`, `.github/workflows/release.yml`, `config`, `DESIGN.md`.

- Build the Phasepatch wordmark/app icon to match the neutral-carbon pro-audio identity. Use `Phasepatch` consistently in the native title bar, `Phasepatch.app` bundle filename, Finder display name, Info.plist, local-network explanation, About screen, release assets and docs. Treat the existing name and protocol identifiers independently. Retain the legacy `rkbx_link` executable and `--cli`/`--headless` paths as compatibility aliases until an intentional migration is agreed, and preserve user-configured sACN source names.
- Decouple display name, executable name, bundle ID and persistent app-data identity in `build_app.sh`/`main.rs`. Initially reuse `~/Library/Application Support/rkbx_link`, or perform an explicit, idempotent copied migration to the Phasepatch data directory. Preserve configuration, offsets, saved relative/absolute file destinations, setlists and existing data. Keep user-edited config out of bundled release defaults.
- Keep the Phasepatch app release/version check independent. Compile the reviewed macOS-specific offset table into the executable, remove the upstream license and download workflow, and let the operator select the matching built-in version before reconnecting. Redact sensitive values from diagnostics.
- Stage a new bundle before replacing a previous build. Generate the iconset, include necessary config/offset resources and licensing/setup documentation, and validate `Info.plist`, executable/resource paths and code signing. Retain the existing GPL-3.0 license text and upstream attribution. Keep the existing Rekordbox re-signing workflow explicit, with instructions for the operator and a validated modified copy where applicable.
- Update the README with actual supported source versions, 1–4 configured versus visible decks, installation, legacy CLI usage, output protocol details, view controls and troubleshooting. Update `DESIGN.md` from the shipped native UI after review, replacing the prior visual-system description with the accepted neutral-carbon tokens, typography and component rules.

**Milestone gate** — Signed `.app` launches from Finder and the legacy binary launches with the old flags/config. Repeated installation/migration preserves operator data and output behavior. No misleading upstream update availability, license exposure or invalid macOS offset replacement. Documentation, attribution and final visual identity match the delivered application.

## 9. integration and release checklist

| Verification | Acceptance |
| --- | --- |
| Analysis decoding | Exact known RGB height/channel values, valid mono and three-band samples, correct entry counts, no panics or invalid allocations on missing/truncated/corrupt data. |
| Analysis lifecycle | Two decks sharing a path, simultaneous loads, reanalysis, late `.EXT`/`.2EX`, load A→B with delayed completion, unload, track reload, Unicode paths, reconnect/config changes. Stale analysis never appears on another generation. |
| Transport correctness | Known grid/phrase transitions, exact boundaries, variable BPM/grid, forward/backward seek, loop, stationary playback, 0/positive/negative compensation, no master and deliberate handover. Raw viewer position and overlays agree; existing output semantics remain compatible. |
| Protocol compatibility | Verify loopback OSC addresses, current actual deck-index convention, argument types, phrase formats, beat/subdivision/trigger and autorelease, metadata interval/repeat and empty metadata. Verify Link behavior/peers, sACN universe/channels/target semantics, current-track three-line file and setlist append/deduplication. |
| Configuration failures | Invalid fields, bind failure and failed config save, one/three-deck config round-trip, live toggle while another draft is dirty, disabled modules, profile reload; accurate applied status and unaffected other routes. |
| Performance | Measure original and revised p50/p95/p99 tick times and actual rate/send gaps at the configured 120 Hz target under track load, waveform rendering, resize/zoom, Patch and History. No decode/parse or disk read on the real-time tick, no growing array copies/queues. Smooth display cadence independent of output cadence. Set acceptable tolerances using the baseline on the same machine. |
| Native visual and interaction | At 940 × 660, 740 × 520 and 1400 × 900, verify all three layouts, 1–4 decks, empty/unavailable/stale/fault states, typography, contrast, master badge, fixed lane order, keyboard focus/zoom, long titles, hit-testing and Follow. Compare actual native captures against the archived design studies and fix material alignment/legibility issues. |
| Live Rekordbox | Test the known Apple Silicon 7.2.20.0354 profile and two validated decks against actual Rekordbox playback/analysis and downstream packets. Verify supported 3/4-deck offsets separately before claiming four-deck compatibility for that build. Exercise load/eject/reload, master handover, streaming analysis and source disconnect/reconnect. |
| Release package | Fresh profile, existing config upgrade, Finder launch, command-line launch, local network and memory-access diagnostics, validated bundle resources and version, signed bundle, no accidental overwrite of data or working app. |

Run the existing and relevant new tests against the same locked dependencies. Start with `cargo test --locked`, `python3 -m unittest discover -s tests -p 'test_resign_rekordbox.py' -v`, shell syntax checks, `cargo build --release --locked` and the actual bundle script. Socket-dependent tests need permitted loopback access, and a passing unit test does not establish live Rekordbox packet delivery. The live test and native render review are release gates.

The final deliverable is a functioning native monitor with the approved visual system, real multi-deck analysis, three selectable layouts, reliable signal routing and inspectable operational state, distributed as `Phasepatch.app`.

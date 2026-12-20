# ![Phasepatch](docs/readme-header.png)

<p align="center">
  <a href="https://github.com/adityarathod/phasepatch/releases/latest">Download</a> ·
  <a href="MACOS_SETUP.md">Setup</a> ·
  <a href="#example-integrations">Example integrations</a> ·
  <a href="#attribution-and-license">Attribution and license</a>
</p>

Phasepatch is a native macOS performance monitor and signal-routing workstation for Rekordbox. It reads track metadata, position, tempo, beatgrid and song structure from the running Rekordbox process and displays analysis waveforms. It sends timing and track information to lighting and visuals software over OSC, Ableton Link, sACN and files.

![Phasepatch monitor showing two live Rekordbox decks, RGB waveforms and phrase analysis](docs/monitor-screenshot.png)

Phasepatch is an independent project and is not affiliated with AlphaTheta or Pioneer DJ.

## Installation

Phasepatch targets macOS, with Apple Silicon Rekordbox support. Build the app from source using the instructions below, or extract a Phasepatch macOS archive from [releases](https://github.com/adityarathod/phasepatch/releases). Launch `Phasepatch.app` alongside a supported Rekordbox build with memory-access permissions. See [macOS setup](MACOS_SETUP.md) for the re-signing procedure and verified builds.

1. Launch the corresponding Rekordbox build with tracks loaded. A separately modified Rekordbox app with memory-access permissions is supported.
2. In **Setup**, select the matching bundled Rekordbox profile and configure the number of tracked decks (1–4). Apply the changes.
3. In **Patch**, enable and configure the output routes. Inspect their local initialization, successful transmission or writes, errors and, for Ableton Link, peer count.
4. Use **Monitor** for live waveforms and musical structure, and **History** for observed master-track transitions and technical diagnostics.

Phasepatch uses `~/Library/Application Support/rkbx_link` for operator data. The existing configuration, relative output paths, setlists and viewer preferences are retained across installations. A standalone executable uses its current working directory. The official release archive uses Developer ID signing and Apple notarization. Local builds are signed ad-hoc by default.

The Apple Silicon app bundle contains the executable, built-in offset profiles, default configuration, re-signing utility, documentation and license. Running the bundle requires compatible macOS system libraries and Rekordbox with memory-access permissions. Rust and the build toolchain are needed only when building from source.

### Rekordbox profiles

| Profile | Status |
| --- | --- |
| `7.2.20` | Apple Silicon build `7.2.20.0354`, verified on decks 1–2. Decks 3–4 offsets are inferred and require live validation. |
| `7.2.18`, `7.2.17`, `7.2.8` | Community profiles inherited from rkbx_link. These builds require separate validation. |

The checked-in `data/offsets-macos` profiles are embedded in the Phasepatch executable for both GUI and CLI operation. Existing external offset files remain on disk and are ignored. There is no license key, subscription, or external offset download. For an unsupported Rekordbox build, update the profiles in source, rebuild and verify the new offsets before relying on them.

## Monitor controls

| Control | Behavior |
| --- | --- |
| Extended / Stack / Clock | Three layouts with shared detail and overview waveforms. |
| Deck count / selection | Choose 1–4 visible lanes or cycle visible deck combinations, independently of the number of tracked decks. |
| Deck label | Focus a deck, then click again to restore lanes. |
| Zoom / `+` or `−` | 8, 16, 32 and 64 seconds of detail, linked across lanes. |
| RGB / 3-band / Mono | Cycle colors while retaining the shared three-band amplitude envelope when available. Three-band colors are low blue, mid amber, high white, and dark amber for low/mid overlap. |
| Click waveform or overview | Inspect another position locally. Horizontal scroll pans and vertical scroll zooms. |
| Follow / `F` | Return to current source position. |
| `⌘1` / `⌘2` / `⌘3` / `⌘4` | Monitor / Patch / Setup / History. |
| `⌘S` / `⌘R` | Apply staged settings / reconnect. |

Monitor uses source position and actual analysis beat timestamps. Remaining time is approximate when derived from the analysis duration. Missing, late and stale analysis is identified explicitly. Local waveform inspection has no effect on playback or output timing. The signed output offset is shown separately from source timing.

`keeper.keep_warm` enables continuous tracking of nonmaster decks. History records observed master tracks and can be copied as CSV. The existing setlist exporter remains independent of session history. Monitor preferences are written to `monitor.preferences` in the application data directory.

## Build and legacy CLI

Build from the repository on an Apple Silicon Mac with Rust and Xcode command-line tools installed.

```sh
cargo test --locked
python3 -m unittest discover -s tests -p 'test_resign_rekordbox.py' -v
cargo build --release --locked
./build_app.sh --skip-build
```

The bundle uses the legacy executable name `rkbx_link`. `SIGN_IDENTITY` selects an explicit signing identity for `build_app.sh`. See [macOS setup](MACOS_SETUP.md) for memory access and distribution details.

To produce a signed, portable release archive with compiler paths remapped, run `./build_app.sh --zip`. The resulting `Phasepatch-1.2.0-macos-arm64.zip` contains the verified app bundle.

The standalone binary preserves the original CLI flags and configuration format. Use the included `config` or copy `assets/default-config` to a new standalone working directory before launching the binary.

```sh
./target/release/rkbx_link --headless
# --cli is an equivalent alias
```

For a local native fixture view without attaching to Rekordbox or sending outputs, run:

```sh
./target/release/rkbx_link --fixture /path/to/ANLZ0000.DAT /path/to/another/ANLZ0000.DAT
```

Sibling `.EXT` and `.2EX` files are discovered automatically.

## Output routes

| Protocol | Output |
| --- | --- |
| Ableton Link | Master tempo and beat phase. |
| OSC | Tempo, beat subdivisions and triggers, time, phrases and metadata for the master and individual decks. |
| sACN | Master tempo and wrapping beat counter in two DMX channels. |
| Track file | Current observed master track title, artist and album. |
| Setlist file | Timestamped master-track entries with append/resume semantics. |

The local status in Patch reports the instance's initialization, local sends/writes or Link session commits, and errors. Successful UDP transmission means the local socket accepted a packet. Remote receipt is unverified. Link peer count indicates visible peers and does not establish their synchronization accuracy.

When the source stops, disconnects or reconnects, the local transport display is invalidated. Source-driven OSC and sACN updates stop until tracking resumes, so receivers may retain their last values. Files retain their previous on-disk contents. An enabled Link session continues free-running at its last tempo without new advancing Rekordbox beats. Disable a route in Patch to close its local instance.

## Example integrations

### TouchDesigner

Phasepatch can send live Rekordbox timing and track information to TouchDesigner over OSC. The reference architecture uses the default local OSC destination of `127.0.0.1:4460` and a single OSC In DAT to route the messages to visual parameters. See [OSC configuration](#open-sound-control-osc) for additional message addresses and settings.

![Rekordbox to TouchDesigner reference architecture, showing Phasepatch reading process memory and analysis files and routing OSC timing and metadata to TouchDesigner](docs/reference-architecture.png)

## Configuration

The configuration file is `config` in the application data directory for the bundle, or the current working directory for the standalone binary. The file uses one key and value per line. Lines beginning with `#` are comments. Patch and Setup edit staged settings. Apply validates and commits changes, with recovery if an output fails to initialize or a save fails. Live route toggles save only that enable setting. Existing comments and unknown configuration keys are retained.

### Application and tracking

| Key | Value |
| --- | --- |
| `app.auto_update` | Check for Phasepatch app releases at startup. `true` or `false`. |
| `app.debug` | Enable verbose diagnostics. `true` or `false`. |
| `keeper.rekordbox_version` | Bundled profile name matching the source, e.g. `7.2.20`. |
| `keeper.update_rate` | Tracking target in Hz, 1–1000. The bundled configuration uses 120 Hz. |
| `keeper.slow_update_every_nth` | Refresh slower metadata every Nth tick, 1–10000. The bundled configuration uses 10. |
| `keeper.delay_compensation` | Signed offset in milliseconds. Positive values advance exported beat/phrase timing, negative values delay it. OSC `/time` remains raw source time. |
| `keeper.keep_warm` | Continuously track nonmaster decks. Enable for smooth handovers or per-deck outputs. |
| `keeper.decks` | Number of tracked decks, 1–4, within available offset profiles. Empty decks are permitted. |
| `display.enabled` | Headless-only periodic deck information in the terminal. |
| `display.interval` | Headless display update interval, in seconds. |

The legacy `app.licensekey` and `app.yes_to_all` keys have no effect in Phasepatch. Application updates check the Phasepatch release stream. Existing configuration remains usable.

### Ableton Link

| Key | Value |
| --- | --- |
| `link.enabled` | Enable Ableton Link. |
| `link.cumulative_error_tolerance` | Cumulative phase error in beats before a correction. Default `0.05`. |

### Open Sound Control (OSC)

| Key | Value |
| --- | --- |
| `osc.enabled` | Enable OSC. |
| `osc.source` | Local address and port to bind, e.g. `127.0.0.1:4450`. |
| `osc.destination` | Receiver address and port, e.g. `127.0.0.1:4460`. |
| `osc.send_every_nth` | Send time, subdivisions and triggers every Nth update. Use `2` at 120 Hz for approximately 60 Hz output. |
| `osc.metadata_interval` | Resend cached track metadata at this interval in seconds, including paused tracks. Use `0` for change-only sends. The bundled configuration uses `1.0`. |
| `osc.phrase_output_format` | `string`, `int` or `float`. |
| `osc.trigger_autorelease` | When enabled, beat triggers also send a `0.0` release value near the end of the subdivision. |

Time, phase and trigger message streams can be selected by scope. Use `master` for the current master deck and `n` for individual decks. BPM and track changes are sent independently of these toggles. Empty metadata on unload is also sent and repeated so receivers can clear previous values.

| Config key | Value |
| --- | --- |
| `osc.msg.<scope>/beat/subdiv` | Comma-separated positive periods in beats, e.g. `4,1,0.25`. Empty to disable. |
| `osc.msg.<scope>/beat/trigger` | Comma-separated positive trigger periods in beats. Empty to disable. |
| `osc.msg.<scope>/time` | Enable raw position in seconds. |
| `osc.msg.<scope>/phrase` | Enable current/next phrase and countdown. |

#### OSC message addresses

The deck identifier is `master` for the current Rekordbox master or a zero-based number (`0`, `1`, `2`, `3`) for a specific deck. Monitor labels them D1–D4.

| Address | OSC type and meaning |
| --- | --- |
| `/<deck>/bpm/current` | float, current BPM |
| `/<deck>/bpm/original` | float, beatgrid tempo |
| `/<deck>/beat/subdiv/<period>` | float, normalized 0–1 position within the subdivision. `0.25` is a sixteenth note and `4` is one bar in 4/4. |
| `/<deck>/beat/trigger/<period>` | float, `1.0` at a subdivision crossing and optional `0.0` release |
| `/<deck>/time` | float, raw source position in seconds |
| `/<deck>/track/title` | string, title |
| `/<deck>/track/artist` | string, artist |
| `/<deck>/track/album` | string, album |
| `/<deck>/phrase/current` | string/int/float according to phrase format |
| `/<deck>/phrase/next` | string/int/float according to phrase format |
| `/<deck>/phrase/countin` | float, beats until the next phrase |

String phrases use the original Rekordbox labels. Integer/float modes map labels to the legacy categories below. Unknown/empty labels use 0.

| Number | Low/mid mood | High mood |
| --- | --- | --- |
| 1 | Intro | Intro 1/2 |
| 2 | Verse 1–6 | Up 1–3 |
| 3 | Chorus | Chorus 1/2 |
| 4 | Bridge | Down |
| 5 | Outro | Outro 1/2 |

### Track file

| Key | Value |
| --- | --- |
| `file.enabled` | Enable current-track output. |
| `file.filename` | Output path. Default `current_track.txt`. |

The file is rewritten on observed master-track change. Its three lines contain title, artist and album in that order.

### Setlist file

| Key | Value |
| --- | --- |
| `setlist.enabled` | Enable setlist output. |
| `setlist.separator` | Separator between artist and title. The bundled configuration uses `-`. |
| `setlist.filename` | Output path. Default `setlist.txt`. |

The first line is the start time in Unix seconds. Subsequent lines contain elapsed time since setlist start, followed by artist, separator and title. Existing files are resumed and repeated master-track entries are deduplicated across reloads.

### sACN

| Key | Value |
| --- | --- |
| `sacn.enabled` | Enable sACN. |
| `sacn.source` | Local IP address or IP:port. |
| `sacn.targets` | Comma-separated target IPs or IP:port values in unicast mode. |
| `sacn.priority` | Packet priority, 1–200. |
| `sacn.start_channel` | First DMX channel, 1–511. Two channels are used. |
| `sacn.universe` | Universe, 1–63999. |
| `sacn.mode` | `multicast` or `unicast`. |
| `sacn.source_name` | Source name (1–63 ASCII characters). Existing source names are preserved. |

At `start_channel`, the tempo is sent as a rounded integer from 0–250. At `start_channel+1`, a wrapping beat counter increases from 0–255.

## Troubleshooting

- **Rekordbox attachment fails.** Verify that the running app's exact build matches a supported profile. Quit any duplicate Rekordbox processes. Check memory-access permissions and follow [macOS setup](MACOS_SETUP.md).
- **Some decks are unavailable.** Check the configured deck count against Rekordbox and the selected profile. Deck availability and source build appear in Setup.
- **Analysis is missing or incomplete.** Streaming tracks can produce analysis incrementally. Phasepatch retries changes asynchronously and uses whatever valid analysis is available. Re-analyze the track in Rekordbox if files remain missing.
- **Outputs are unavailable.** Open Patch for local initialization, activity, endpoint and error details. Check that the configured socket is available and that the receiver permits local network traffic.
- **An app issue persists.** Open History → Diagnostics, copy the relevant log entries and [report the issue](https://github.com/adityarathod/phasepatch/issues). Include the Phasepatch version, Rekordbox build and deck configuration. For CLI diagnostics, enable `app.debug` and run `rkbx_link --headless` in Terminal.

## Attribution and license

Phasepatch is a modified version of [rkbx_link](https://github.com/grufkork/rkbx_link), created by grufkork and developed by its contributors. The original engine, outputs and community macOS support are the foundation of this fork. See the repository's commit history for contributor attribution.

Phasepatch is distributed under the GNU General Public License, version 3, as inherited from rkbx_link. The full original [LICENSE](LICENSE) is included in the source and application bundle. The software is provided without warranty. The [Phasepatch source repository](https://github.com/adityarathod/phasepatch) contains this modified version.

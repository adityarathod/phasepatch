# macOS setup for Phasepatch

## Configuration

`Phasepatch.app` uses the legacy `~/Library/Application Support/rkbx_link` data directory. The standalone executable `rkbx_link --headless` or `--cli` reads `config` from its current working directory when launched outside the app bundle. Installing a new bundle seeds a missing configuration from the app's default. Existing operator configuration, monitor preferences, setlists and output files are preserved.

The macOS offset profiles for Rekordbox 7.2.20, 7.2.18, 7.2.17 and 7.2.8 are compiled into the executable from `data/offsets-macos`. Select a profile in Setup or set `keeper.rekordbox_version` in the configuration. Adding or modifying a profile requires rebuilding Phasepatch.

the config now selects rekordbox `7.2.20` with two decks. the new arm64 offsets
were discovered on build `7.2.20.0354`; other builds with the same short version
have not been verified.

if you already have a separately modified copy such as `rekordbox - memory access.app`, run it and keep other Rekordbox instances closed. Phasepatch selects a process by name and displays its attached build when available.

empty decks are allowed: null deck pointers are treated as unloaded, and the
other decks keep updating. ejecting a track clears its metadata and cached
analysis; loading another resolves fresh timing pointers automatically. real
memory-access failures still trigger the reconnect path. analysis files that are still streaming are retried asynchronously. Valid beatgrid and phrase data can remain available while waveforms load.

### 7.2.20 offset validation

deck 1/2 bpm, sample position, title/artist, and analysis paths were checked
against the running copy. changing deck 1 from 148 to 149 bpm changed the memory
value accordingly; playback advanced the sample position. both analysis paths
pointed to existing `.DAT` and `.EXT` files with `PMAI` headers. deck 3/4 chains
are inferred and have not been checked with tracks loaded.

the master line uses `match current | deck1 | deck2 | deck3 | deck4`: the first
chain reads the engine's current master pointer; each remaining chain resolves
an object's address, without reading its final field. this follows the engine's
own comparison of the master pointer with each player's state plus `0xC0`.
older byte-index master lines remain supported. these new offsets require the
updated code in this checkout; older binaries cannot parse `match` lines.

During the initial offset work, a ten-second run of the rebuilt binary, with only the live display enabled,
successfully read both tracks, bpms, positions, and parsed beat-grid data from
the modified process. network and file output modules were disabled for this
check. this was a live-session validation, not yet a restart or four-deck
validation.

## Re-signing Rekordbox

the `get-task-allow` entitlement enables debugger access needed for memory reading.
quit rekordbox, then run:

```sh
bash resign_rekordbox.sh
```

the script targets `/Applications/rekordbox 7/rekordbox.app` by default. use the separately modified copy if you already created and validated one. it validates the
existing entitlements before requesting administrator access. empty or invalid
entitlements cause it to stop without changing the app; repair/reinstall
rekordbox before retrying in that case.

it adds boolean `get-task-allow=true`, preserves the other entitlements, and
signs a staged copy with an ad-hoc signature. nested components keep their own
signatures and entitlements. the copy must pass deep, strict signature validation
and entitlement checks before installation. installation failures trigger
rollback; a successful run prints the retained original backup path.

the modified app no longer has its vendor signature, and macos may block launch.
the script reports gatekeeper's assessment separately from signature validation.
it does not change sip settings or guarantee that injection or memory access
will succeed. app updates or reinstalls may replace the modified signature.

## Adding an offset profile

Edit `data/offsets-macos` with the version-specific master, current BPM, sample position, track metadata and analysis path pointer chains. Validate against the exact Rekordbox build and architecture, including deliberate tempo/position changes, master handover and track replacement on each supported deck. Run `cargo test --locked offsets::` to verify profile parsing and rebuild the app with `./build_app.sh`.

## Supporting Programs

### resign_rekordbox.sh

stages and verifies an ad-hoc signed copy with the `get-task-allow` entitlement,
then installs it while retaining the original app as a backup.

## Distribution

`./build_app.sh` builds the locked release, assembles and validates a staged `Phasepatch.app`, and signs it ad-hoc by default. `SIGN_IDENTITY` selects an explicit signing identity. The executable contains its built-in macOS offset profiles, and the bundle contains the default configuration, signing script, documentation and GPL license. The optional release check queries the Phasepatch repository.

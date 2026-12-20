# macOS Setup for rkbx_link

## Configuration

the config now selects rekordbox `7.2.20` with two decks. the new arm64 offsets
were discovered on build `7.2.20.0354`; other builds with the same short version
have not been verified.

the modified app is installed separately as
`/Applications/rekordbox 7/rekordbox - memory access.app`. run that copy, and keep
other rekordbox instances closed: the memory backend selects a process by name.

empty decks are allowed: null deck pointers are treated as unloaded, and the
other decks keep updating. ejecting a track clears its metadata and cached
analysis; loading another resolves fresh timing pointers automatically. real
memory-access failures still trigger the reconnect path. analysis files that
are not ready yet are retried once per second.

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

`cargo test --locked` passed all five tests, and `cargo build --locked` passed.
a ten-second run of the rebuilt binary, with only the live display enabled,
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

the script targets `/Applications/rekordbox 7/rekordbox.app`. it validates the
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

## Scanning Offsets

- Finding BPM is pretty easy, and then the other BPMs are all close by
  - They share a similar offset structure as the original Windows offsets from 7.2.2
- Finding position
  - Use the memory_browser bin to find the sample position based on the BPM address
    - Move the scrubber around +, -, and 0 a few times and it will be obvious
    - Sample rate is 44100 so moving half a second will be about 22k samples
- Finding song title is easy, search string "Title: x" and there's only one result, heap allocated
  - Load songs onto each deck
  - Find the addresses for all 4 songs
  - Generate a pointermap (original)
  - Change all 4 songs in Rekordbox
  - Search for the new addresses
  - Generate a second pointermap (updated)
  - For each new address (eg track 1)
    - Run a pointer scan on it, use saved pointermap (updated), compare to (original) with original address
    - I ran it with static-only OFF but that may not be necessary
  - Find the ones that are most similar after all 4 scans
- Finding ANLZ path
  - Find the ANLZ path by analyzing a song and then using the anlz_paths tool to find the most recently updated file
  - String search for the .DAT file, grab the address thats on the heap, there should only be 1
  - Generate pointermap 1
  - Unload and reload the same song from the same deck
  - Generate pointermap 2
  - Pointer scan, static, 3 deep
  - Compare pointermap 2 against pointermap 1

## Supporting Programs

### resign_rekordbox.sh

stages and verifies an ad-hoc signed copy with the `get-task-allow` entitlement,
then installs it while retaining the original app as a backup.

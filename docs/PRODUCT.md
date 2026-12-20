# Product

<!-- impeccable:product-schema 1 -->

## Platform

macOS desktop

## Users

The primary user is a visuals or lighting operator taking live DJ data into another production tool. They work alongside the DJ and need to observe musical events, anticipate structural changes in the tracks, and verify the signals feeding their rig.

## Product Purpose

Turn the live state of a DJ performance into useful timing, track information, and musical structure for visual and lighting systems. The intended product is a performance monitoring and synchronization workstation, with full Rekordbox waveform viewing and analysis alongside signal routing.

## Positioning

The existing engine reads Rekordbox playback position, beatgrid, track metadata, and phrase analysis through its process memory and analysis files. It provides both continuous musical timing and upcoming phrase information to connected production software.

## Operating Context

Live performance, rehearsal, and setup. Operators may use the app next to another full production environment such as TouchDesigner, Resolume, or lighting software, including on a shared laptop display. ShowKontrol is a major industry reference for the waveform viewer and monitoring workflow.

## Capabilities and Constraints

- The current desktop app uses Rust and GPUI with a worker-thread telemetry engine.
- The engine tracks one to four configured Rekordbox decks, observes the designated master, and reads tempo, beat phase, elapsed track time, metadata, current and next phrase, and analysis availability. The shipped macOS offsets are version-specific, and support varies by build and deck configuration.
- Output modules include OSC, Ableton Link, sACN, current-track files, and setlist files. Their data scopes and configuration differ by protocol.
- Existing runtime state distinguishes source attachment, local module initialization, and errors. Remote receipt, transport playing/on-air state, and waveform visualization are additional capabilities to develop.
- The proposed waveform viewer would combine Rekordbox analysis waveforms, beatgrids, phrase boundaries, and live track positions. It should support both whole-track overview and detailed inspection near the playhead. Additional inputs and outputs remain open decisions.

## Brand Commitments

Phasepatch is the independent product identity for the entire project, distributed on macOS as `Phasepatch.app`. The app should belong in professional performance environments and accurately represent the signals it observes and sends.

## Evidence on Hand

- `README.md` and `config` document the supported workflows and protocol options.
- `src/engine.rs`, `src/beatkeeper.rs`, and `src/outputmodules/` define the available runtime data and operations.
- `src/ui/` and [DESIGN.md](DESIGN.md) capture the existing desktop interface.

## Product Principles

- Make the current musical state and the next meaningful event legible at a glance.
- Make source ownership, signal routing, and output status inspectable.
- Represent missing or stale data and local versus remote status accurately.
- Keep performance monitoring available during setup and recovery, and protect the running show from unintended disruptive edits.
- Keep the full musical structure and impending transitions visible during live operation.

use crate::analysis::{AnalysisLoader, AnalysisRequest, AnalysisState, TrackAnalysis};
use crate::config::Config;
use crate::log::ScopedLogger;
use crate::memory::MemReader;
use crate::memory::MemoryReadError;
use crate::memory::MemoryReadErrorType;
use crate::memory::PointerChainValue;
use crate::offsets::MasterDeckOffset;
use crate::outputmodules::ModuleDefinition;
use crate::outputmodules::OutputModule;
use crate::RekordboxOffsets;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

static NEXT_CONNECTION_EPOCH: AtomicU64 = AtomicU64::new(1);

use crate::memory::optional_pointer_read;

pub struct Rekordbox {
    masterdeck_index: MasterDeckOffset,
    current_bpms: Vec<PointerChainValue<f32>>,
    sample_positions: Vec<PointerChainValue<i64>>,
    track_infos: Vec<PointerChainValue<[u8; 200]>>,
    anlz_paths: Vec<PointerChainValue<[u8; 500]>>,
    deckcount: usize,
    mem: MemReader,
}

impl Rekordbox {
    pub fn new(offsets: RekordboxOffsets, decks: usize) -> Result<Self, MemoryReadError> {
        let mem = crate::memory::MemReader::new()?;
        if let Some(build) = mem.source_build() {
            let profile = &offsets.rbversion;
            if build != profile && !build.starts_with(&format!("{profile}.")) {
                return Err(MemoryReadError {
                    pointer: None,
                    address: 0,
                    detail: Some(format!("Attached Rekordbox build {build} does not match selected profile {profile}")),
                    error_type: MemoryReadErrorType::ReadMemoryFailed,
                });
            }
        }

        let max_decks = offsets
            .current_bpm
            .len()
            .min(offsets.sample_position.len())
            .min(offsets.track_info.len())
            .min(offsets.anlz_path.len())
            .min(4);
        if max_decks == 0 {
            return Err(MemoryReadError {
                pointer: None,
                address: 0,
                detail: Some("Offsets file contains no deck pointer chains".into()),
                error_type: MemoryReadErrorType::ReadMemoryFailed,
            });
        }
        let decks = decks.clamp(1, max_decks);

        let current_bpms = mem.new_pointerchain_values(&offsets.current_bpm[0..decks]);
        let sample_positions = mem.new_pointerchain_values(&offsets.sample_position[0..decks]);
        let track_infos = mem.new_pointerchain_values(&offsets.track_info[0..decks]);
        let anlz_paths = mem.new_pointerchain_values(&offsets.anlz_path[0..decks]);

        let deckcount = current_bpms.len();

        Ok(Self {
            current_bpms,
            sample_positions,
            masterdeck_index: offsets.masterdeck_index,
            deckcount,
            track_infos,
            anlz_paths,
            mem,
        })
    }
    pub fn source_build(&self) -> Option<&str> {
        self.mem.source_build()
    }
}

trait RekordboxSource {
    fn deck_count(&self) -> usize;
    fn read_timing_data(&self, deck: usize) -> Result<TimingDataRaw, MemoryReadError>;
    fn read_masterdeck_index(&self) -> Result<usize, MemoryReadError>;
    fn get_track_infos(&self) -> Result<Vec<TrackInfo>, MemoryReadError>;
    fn get_anlz_paths(&self, loaded: &[bool]) -> Result<Vec<String>, MemoryReadError>;
}

impl RekordboxSource for Rekordbox {
    fn deck_count(&self) -> usize {
        self.deckcount
    }

    fn read_timing_data(&self, deck: usize) -> Result<TimingDataRaw, MemoryReadError> {
        let sample_position = self.sample_positions[deck].read(&self.mem)?;
        let current_bpm = self.current_bpms[deck].read(&self.mem)?;

        Ok(TimingDataRaw {
            current_bpm,
            sample_position,
        })
    }

    fn read_masterdeck_index(&self) -> Result<usize, MemoryReadError> {
        match &self.masterdeck_index {
            MasterDeckOffset::Index(pointer) => Ok(optional_pointer_read(
                self.mem
                    .new_value::<u8>(pointer)
                    .and_then(|value| value.read(&self.mem)),
            )?
            .map(usize::from)
            .unwrap_or(usize::MAX)),
            MasterDeckOffset::PointerMatch { current, decks } => {
                let master = optional_pointer_read(
                    self.mem
                        .new_value::<usize>(current)
                        .and_then(|value| value.read(&self.mem)),
                )?
                .unwrap_or(0);
                match_master_pointer(master, self.deckcount.min(decks.len()), |deck| {
                    optional_pointer_read(self.mem.resolve_address(&decks[deck]))
                })
            }
        }
    }

    fn get_track_infos(&self) -> Result<Vec<TrackInfo>, MemoryReadError> {
        (0..self.deckcount)
            .map(|i| {
                let Some(raw) = optional_pointer_read(self.track_infos[i].read(&self.mem))? else {
                    return Ok(TrackInfo::default());
                };
                let raw = raw
                    .into_iter()
                    .take_while(|x| *x != 0x00)
                    .collect::<Vec<u8>>();
                let text = String::from_utf8(raw).unwrap_or_else(|_| "ERR".to_string());
                let mut lines = text
                    .lines()
                    .map(|x| x.split_once(": ").unwrap_or(("", "")).1)
                    .map(|x| x.to_string());

                Ok(TrackInfo {
                    title: lines.next().unwrap_or("".to_string()),
                    artist: lines.next().unwrap_or("".to_string()),
                    album: lines.next().unwrap_or("".to_string()),
                })
            })
            .collect()
    }

    fn get_anlz_paths(&self, loaded: &[bool]) -> Result<Vec<String>, MemoryReadError> {
        (0..self.deckcount)
            .map(|i| {
                if !loaded.get(i).copied().unwrap_or(false) {
                    return Ok(String::new());
                }
                let Some(raw) = optional_pointer_read(self.anlz_paths[i].read(&self.mem))? else {
                    return Ok(String::new());
                };
                let raw = raw
                    .into_iter()
                    .take_while(|x| *x != 0x00)
                    .collect::<Vec<u8>>();
                Ok(String::from_utf8(raw).unwrap_or_else(|_| "ERR".to_string()))
            })
            .collect()
    }
}

fn match_master_pointer<E>(
    master: usize,
    deckcount: usize,
    mut resolve_deck: impl FnMut(usize) -> Result<Option<usize>, E>,
) -> Result<usize, E> {
    if master != 0 {
        for deck in 0..deckcount {
            if resolve_deck(deck)? == Some(master) {
                return Ok(deck);
            }
        }
    }
    // The update loop already treats an out-of-range index as no active master.
    Ok(usize::MAX)
}

#[cfg(test)]
mod master_pointer_tests {
    use super::match_master_pointer;

    #[test]
    fn master_switches_by_identity_and_respects_active_decks() {
        let objects = [0x10C0, 0x20C0, 0x30C0, 0x40C0];
        for (master, count, expected) in [
            (0x10C0, 2, 0),
            (0x20C0, 2, 1),
            (0x40C0, 4, 3),
            (0x30C0, 2, usize::MAX),
            (0x90C0, 4, usize::MAX),
        ] {
            assert_eq!(
                match_master_pointer(master, count, |deck| {
                    assert!(deck < count);
                    Ok::<_, ()>(Some(objects[deck]))
                }),
                Ok(expected)
            );
        }
    }

    #[test]
    fn an_empty_first_deck_does_not_hide_a_loaded_second_master() {
        assert_eq!(
            match_master_pointer(0x20C0, 2, |deck| {
                Ok::<_, ()>(if deck == 0 { None } else { Some(0x20C0) })
            }),
            Ok(1)
        );
        assert_eq!(
            match_master_pointer(0x20C0, 2, |_| Ok::<_, ()>(None)),
            Ok(usize::MAX)
        );
    }

    #[test]
    fn no_master_needs_no_deck_reads_and_memory_errors_propagate() {
        assert_eq!(
            match_master_pointer::<()>(0, 4, |_| panic!("must not read")),
            Ok(usize::MAX)
        );
        assert_eq!(
            match_master_pointer(0x10C0, 2, |_| Err("unreadable")),
            Err("unreadable")
        );
    }
}

#[derive(Debug)]
struct TimingDataRaw {
    current_bpm: f32,
    sample_position: i64,
}

#[derive(Debug, PartialEq, Clone)]
pub struct TrackInfo {
    pub title: String,
    pub artist: String,
    pub album: String,
}
impl Default for TrackInfo {
    fn default() -> Self {
        Self {
            title: "".to_string(),
            artist: "".to_string(),
            album: "".to_string(),
        }
    }
}

#[derive(Clone)]
struct ChangeTrackedValue<T> {
    value: T,
}
impl<T: std::cmp::PartialEq> ChangeTrackedValue<T> {
    fn new(value: T) -> Self {
        Self { value }
    }
    fn set(&mut self, value: T) -> bool {
        if self.value != value {
            self.value = value;
            true
        } else {
            false
        }
    }
}

struct ActiveModule {
    id: String,
    module: Box<dyn OutputModule>,
}

pub struct BeatKeeper {
    masterdeck_index: ChangeTrackedValue<usize>,
    offset_samples: i64,
    running_modules: Vec<ActiveModule>,

    track_infos: Vec<ChangeTrackedValue<TrackInfo>>,
    track_trackers: Vec<TrackTracker>,

    anlz_paths: Vec<ChangeTrackedValue<String>>,
    analysis_loader: AnalysisLoader,
    epoch: u64,
    next_generation: u64,
    available_decks: usize,

    logger: ScopedLogger,
    last_error: Option<MemoryReadError>,
    keep_warm: bool,
    decks: usize,

    td_trackers: Vec<TrackingDataTracker>,
    master_td_tracker: TrackingDataTracker,
}

struct TrackingDataTracker {
    bpm_changed: ChangeTrackedValue<f32>,
    original_bpm_changed: ChangeTrackedValue<f32>,
    beat_changed: ChangeTrackedValue<f32>,
    pos_changed: ChangeTrackedValue<i64>,
    phrase: ChangeTrackedValue<String>,
    next_phrase: ChangeTrackedValue<String>,
    next_phrase_in: ChangeTrackedValue<i32>,
}

impl TrackingDataTracker {
    fn new() -> Self {
        Self {
            bpm_changed: ChangeTrackedValue::new(0.),
            original_bpm_changed: ChangeTrackedValue::new(0.),
            beat_changed: ChangeTrackedValue::new(0.),
            pos_changed: ChangeTrackedValue::new(0),
            phrase: ChangeTrackedValue::new("".to_string()),
            next_phrase: ChangeTrackedValue::new("".to_string()),
            next_phrase_in: ChangeTrackedValue::new(0),
        }
    }
}

impl BeatKeeper {
    pub fn new(config: &Config, logger: ScopedLogger) -> Result<Self, String> {
        Self::new_with_waveforms(config, logger, true)
    }

    fn new_with_waveforms(
        config: &Config,
        logger: ScopedLogger,
        waveforms: bool,
    ) -> Result<Self, String> {
        let keeper_config = config.reduce_to_namespace("keeper");
        let analysis_loader = AnalysisLoader::new(waveforms)?;

        let delay_ms: f64 = keeper_config.get_or_default_silent("delay_compensation", 0.0);
        let decks = keeper_config
            .get_or_default_silent("decks", 2usize)
            .clamp(1, 4);

        Ok(BeatKeeper {
            masterdeck_index: ChangeTrackedValue::new(usize::MAX),
            offset_samples: (delay_ms * 44100.0 / 1000.0) as i64,
            track_infos: vec![ChangeTrackedValue::new(Default::default()); 4],
            running_modules: vec![],
            logger,
            last_error: None,
            track_trackers: (0..4).map(|_| TrackTracker::new()).collect(),
            keep_warm: keeper_config.get_or_default_silent("keep_warm", true),
            decks,
            td_trackers: (0..4).map(|_| TrackingDataTracker::new()).collect(),
            master_td_tracker: TrackingDataTracker::new(),
            anlz_paths: vec![ChangeTrackedValue::new(String::new()); 4],
            analysis_loader,
            epoch: NEXT_CONNECTION_EPOCH.fetch_add(1, Ordering::Relaxed),
            next_generation: 0,
            available_decks: 0,
        })
    }

    pub fn update_live_config(&mut self, config: &Config) {
        let keeper_config = config.reduce_to_namespace("keeper");
        let delay_ms: f64 = keeper_config.get_or_default_silent("delay_compensation", 0.0);
        self.offset_samples = (delay_ms * 44100.0 / 1000.0) as i64;
        self.keep_warm = keeper_config.get_or_default_silent("keep_warm", true);
        self.decks = keeper_config
            .get_or_default_silent("decks", 2usize)
            .clamp(1, 4);
    }

    pub fn decks_count(&self) -> usize {
        self.decks
    }

    pub fn master_deck(&self) -> Option<usize> {
        if self.masterdeck_index.value < self.available_decks.min(self.decks) {
            Some(self.masterdeck_index.value)
        } else {
            None
        }
    }

    pub fn available_decks(&self) -> usize {
        self.available_decks
    }

    pub fn connection_epoch(&self) -> u64 {
        self.epoch
    }

    pub fn deck_snapshots(&self) -> Vec<crate::engine::DeckSnapshot> {
        (0..self.decks)
            .map(|i| {
                let tracker = &self.track_trackers[i];
                let td = &self.td_trackers[i];
                let sample = tracker.sample.as_ref();
                let available = i < self.available_decks;
                let loaded = available && self.track_infos[i].value != TrackInfo::default();
                let tracked = loaded && (self.keep_warm || self.master_deck() == Some(i));
                let raw_position = sample
                    .filter(|_| tracked && tracker.read_valid)
                    .map(|sample| sample.position as f64 / 44100.0);
                let analysis = tracker.analysis.clone();
                let source_beat = raw_position.and_then(|time| {
                    analysis
                        .as_ref()
                        .and_then(|analysis| analysis.beat_at(time))
                });
                let source_phrase = raw_position.and_then(|time| {
                    analysis
                        .as_ref()
                        .and_then(|analysis| analysis.phrase_at(time))
                });
                let next_phrase = source_phrase.and_then(|phrase| {
                    let analysis = analysis.as_ref()?;
                    let next = analysis
                        .phrases
                        .partition_point(|p| p.start <= phrase.start);
                    analysis.phrases.get(next)
                });
                crate::engine::DeckSnapshot {
                    index: i,
                    is_master: self.master_deck() == Some(i),
                    loaded,
                    track: self.track_infos[i].value.clone(),
                    bpm: td.bpm_changed.value,
                    original_bpm: source_beat.map_or(0.0, |(_, bpm, _)| bpm),
                    beat: source_beat.map_or(0.0, |(beat, _, _)| beat),
                    time_secs: td.pos_changed.value as f32 / 44100.0,
                    phrase: source_phrase.map_or_else(String::new, |p| p.label.clone()),
                    next_phrase: next_phrase.map_or_else(String::new, |p| p.label.clone()),
                    next_phrase_in: next_phrase
                        .zip(source_beat)
                        .map_or(0, |(phrase, (_, _, beat))| {
                            phrase.beat.saturating_sub(beat) as i32
                        }),
                    has_beatgrid: analysis.as_ref().is_some_and(|a| !a.grid.is_empty()),
                    has_song_structure: analysis.as_ref().is_some_and(|a| a.has_phrase_data()),
                    available,
                    generation: tracker.generation,
                    connection_epoch: self.epoch,
                    sample_at: sample.map(|sample| sample.at),
                    raw_position,
                    output_position: raw_position
                        .map(|position| position + self.offset_samples as f64 / 44100.0),
                    measured_bpm: sample
                        .filter(|_| raw_position.is_some())
                        .and_then(|sample| sample.bpm),
                    playback_rate: sample
                        .filter(|_| raw_position.is_some())
                        .and_then(|sample| {
                            sample
                                .bpm
                                .zip(source_beat)
                                .map(|(bpm, (_, original, _))| f64::from(bpm / original))
                        }),
                    moving: raw_position.is_some() && tracker.moving,
                    discontinuity: tracker.discontinuity,
                    analysis,
                    analysis_state: tracker.analysis_state,
                }
            })
            .collect()
    }

    pub fn remove_module(&mut self, id: &str) -> bool {
        if let Some(pos) = self.running_modules.iter().position(|m| m.id == id) {
            self.running_modules.remove(pos);
            true
        } else {
            false
        }
    }

    pub fn remove_all_modules(&mut self) {
        self.running_modules.clear();
    }

    pub fn has_module(&self, id: &str) -> bool {
        self.running_modules.iter().any(|m| m.id == id)
    }

    pub fn module_status_summary(&self, id: &str) -> Option<String> {
        self.running_modules
            .iter()
            .find(|m| m.id == id)
            .and_then(|m| m.module.status_summary())
    }

    pub fn module_health(&self, id: &str) -> Option<crate::outputmodules::ModuleHealth> {
        self.running_modules
            .iter()
            .find(|module| module.id == id)
            .map(|module| module.module.health())
    }

    pub fn insert_module(
        &mut self,
        id: String,
        mut module: Box<dyn OutputModule>,
        replay_state: bool,
    ) {
        // Ensure any previous instance is dropped before installing the new one
        self.remove_module(&id);
        if replay_state {
            self.replay_state_to_module(&id, module.as_mut());
        }
        self.running_modules.push(ActiveModule { id, module });
    }

    pub fn replay_state_to_module(&self, id: &str, module: &mut dyn OutputModule) {
        let master = self.master_deck();
        module.master_deck_changed(master);

        for i in 0..self.decks {
            if self.track_infos[i].value != TrackInfo::default() {
                module.track_changed(&self.track_infos[i].value, i);
                module.bpm_changed(self.td_trackers[i].bpm_changed.value, i);
                let original_bpm = self.td_trackers[i].original_bpm_changed.value;
                if original_bpm > 0.0 {
                    module.original_bpm_changed(original_bpm, i);
                }
                module.beat_update(self.td_trackers[i].beat_changed.value, i);
                module.time_update(self.td_trackers[i].pos_changed.value as f32 / 44100.0, i);
                module.phrase_changed(&self.td_trackers[i].phrase.value, i);
                module.next_phrase_changed(&self.td_trackers[i].next_phrase.value, i);
                module.next_phrase_in(self.td_trackers[i].next_phrase_in.value, i);
            }
        }

        if let Some(master_idx) = master {
            if self.track_infos[master_idx].value != TrackInfo::default() {
                // Skip duplicate setlist log entries when hot-reloading modules
                if id != "setlist" {
                    module.track_changed_master(&self.track_infos[master_idx].value);
                }
                module.bpm_changed_master(self.master_td_tracker.bpm_changed.value);
                let original_bpm = self.master_td_tracker.original_bpm_changed.value;
                if original_bpm > 0.0 {
                    module.original_bpm_changed_master(original_bpm);
                }
                module.beat_update_master(self.master_td_tracker.beat_changed.value);
                module
                    .time_update_master(self.master_td_tracker.pos_changed.value as f32 / 44100.0);
                module.phrase_changed_master(&self.master_td_tracker.phrase.value);
                module.next_phrase_changed_master(&self.master_td_tracker.next_phrase.value);
                module.next_phrase_in_master(self.master_td_tracker.next_phrase_in.value);
            }
        }
    }

    pub fn reset_playback_state(&mut self) {
        for path in &mut self.anlz_paths {
            path.value.clear();
        }
        self.analysis_loader.set_requests(Default::default());
        self.epoch = NEXT_CONNECTION_EPOCH.fetch_add(1, Ordering::Relaxed);
        self.available_decks = 0;
        self.masterdeck_index = ChangeTrackedValue::new(usize::MAX);
        self.track_infos = vec![ChangeTrackedValue::new(Default::default()); 4];
        self.track_trackers = (0..4).map(|_| TrackTracker::new()).collect();
        self.td_trackers = (0..4).map(|_| TrackingDataTracker::new()).collect();
        self.master_td_tracker = TrackingDataTracker::new();
        for active in &mut self.running_modules {
            active.module.master_deck_changed(None);
        }
    }

    pub fn clear_last_error(&mut self) {
        self.last_error = None;
    }

    pub fn step(&mut self, rb: &Rekordbox, slow_update: bool) -> Result<(), MemoryReadError> {
        self.update(rb, slow_update)
    }

    pub fn start(
        offsets: RekordboxOffsets,
        modules: Vec<ModuleDefinition>,
        config: Config,
        logger: ScopedLogger,
    ) {
        let keeper_config = config.reduce_to_namespace("keeper");
        let update_rate = keeper_config.get_or_default("update_rate", 50u64).max(1);
        let slow_update_denominator = keeper_config
            .get_or_default("slow_update_every_nth", 50u64)
            .max(1);

        let mut keeper = match BeatKeeper::new_with_waveforms(&config, logger.clone(), false) {
            Ok(k) => k,
            Err(e) => {
                logger.err(&e);
                return;
            }
        };

        logger.info("Active modules:");
        for module in modules {
            if !config.get_or_default(&format!("{}.enabled", module.config_name), false) {
                continue;
            }
            logger.info(&format!(" - {}", module.pretty_name));

            let conf = config.reduce_to_namespace(&module.config_name);
            match (module.create)(conf, ScopedLogger::new(&logger.logger, &module.pretty_name)) {
                Ok(instance) => {
                    keeper.insert_module(module.config_name, instance, false);
                }
                Err(msg) => {
                    logger.err(&format!(
                        "Failed to start module {}: {msg}",
                        module.pretty_name
                    ));
                }
            }
        }

        let mut rekordbox = None;

        let period = Duration::from_micros(1_000_000 / update_rate);
        let mut n = 0;

        logger.info("Looking for Rekordbox...");

        loop {
            if let Some(rb) = &rekordbox {
                let update_start_time = std::time::Instant::now();
                if let Err(e) = keeper.step(rb, n == 0) {
                    keeper.report_error(e);

                    rekordbox = None;
                    keeper.reset_playback_state();
                    logger.err("Connection to Rekordbox lost");
                    logger.info("Reconnecting in 3s...");
                    thread::sleep(Duration::from_secs(3));
                } else {
                    n = (n + 1) % slow_update_denominator;
                    let elapsed = update_start_time.elapsed();
                    if period > elapsed {
                        thread::sleep(period - elapsed);
                    }
                }
            } else {
                match Rekordbox::new(offsets.clone(), keeper.decks_count()) {
                    Ok(rb) => {
                        rekordbox = Some(rb);
                        logger.good("Connected to Rekordbox!");
                        keeper.clear_last_error();
                    }
                    Err(e) => {
                        keeper.report_error(e);
                        logger.info("...");
                        thread::sleep(Duration::from_secs(3));
                    }
                }
            }
        }
    }

    fn update(
        &mut self,
        rb: &impl RekordboxSource,
        slow_update: bool,
    ) -> Result<(), MemoryReadError> {
        let active_decks = self.decks.min(rb.deck_count());
        self.available_decks = active_decks;

        let observed_master = rb.read_masterdeck_index()?;
        let masterdeck_index_changed =
            self.masterdeck_index
                .set(if observed_master < active_decks {
                    observed_master
                } else {
                    usize::MAX
                });
        if masterdeck_index_changed {
            self.master_td_tracker = TrackingDataTracker::new();
            let master_opt = if self.masterdeck_index.value < active_decks {
                Some(self.masterdeck_index.value)
            } else {
                None
            };
            for active in &mut self.running_modules {
                active.module.master_deck_changed(master_opt);
            }
        }

        let mut masterdeck_track_changed = false;
        let mut master_timing_reset = false;

        if slow_update {
            let tracks = rb.get_track_infos()?;
            let loaded: Vec<bool> = tracks
                .iter()
                .take(active_decks)
                .map(|track| *track != TrackInfo::default())
                .collect();
            let paths = rb.get_anlz_paths(&loaded)?;
            for (i, track) in tracks.into_iter().take(active_decks).enumerate() {
                let path = if track == TrackInfo::default() {
                    String::new()
                } else {
                    paths.get(i).cloned().unwrap_or_default().replace("\\", "/")
                };
                let metadata_changed = self.track_infos[i].set(track);
                let path_changed = self.anlz_paths[i].set(path);
                if metadata_changed || path_changed {
                    let path = &self.anlz_paths[i].value;
                    let tracker = &mut self.track_trackers[i];
                    // An analysis path can appear late or temporarily disappear.
                    // Only a different known path or metadata transition identifies
                    // a replacement track; every path change invalidates its load.
                    let replacement = path_changed
                        && !path.is_empty()
                        && !tracker.last_path.is_empty()
                        && tracker.last_path != *path;
                    let track_changed = metadata_changed || replacement;
                    self.next_generation = self.next_generation.wrapping_add(1);
                    if track_changed {
                        for active in &mut self.running_modules {
                            // Keep legacy metadata callbacks tied to metadata changes.
                            if metadata_changed {
                                active.module.track_changed(&self.track_infos[i].value, i);
                            }
                            active.module.time_update(0.0, i);
                            active.module.phrase_changed("", i);
                            active.module.next_phrase_changed("", i);
                            active.module.next_phrase_in(0, i);
                        }
                        *tracker = TrackTracker::new();
                        tracker.generation = self.next_generation;
                        self.td_trackers[i] = TrackingDataTracker::new();
                        if self.masterdeck_index.value == i {
                            self.master_td_tracker = TrackingDataTracker::new();
                            masterdeck_track_changed |= metadata_changed;
                            master_timing_reset = true;
                        }
                    }
                    tracker.load_generation = self.next_generation;
                    if !path.is_empty() {
                        tracker.last_path = path.clone();
                    }
                    tracker.analysis = None;
                    tracker.analysis_state = if path.is_empty() {
                        AnalysisState::Unavailable
                    } else {
                        AnalysisState::Loading
                    };
                }
            }
            let desired = std::array::from_fn(|index| {
                (index < active_decks && !self.anlz_paths[index].value.is_empty()).then(|| {
                    AnalysisRequest {
                        path: self.anlz_paths[index].value.clone(),
                        generation: self.track_trackers[index].load_generation,
                        epoch: self.epoch,
                    }
                })
            });
            self.analysis_loader.set_requests(desired);
            for active in &mut self.running_modules {
                active.module.slow_update();
            }
        }

        // Apply completed immutable analysis on the engine thread, at a tick boundary.
        for (index, result) in self.analysis_loader.take_results().into_iter().enumerate() {
            let Some(result) = result else {
                continue;
            };
            let tracker = &mut self.track_trackers[index];
            if result.request.epoch == self.epoch
                && result.request.generation == tracker.load_generation
                && result.request.path == self.anlz_paths[index].value
                && index < active_decks
            {
                let state_changed = tracker.analysis_state != result.state;
                let issues_changed = tracker
                    .analysis
                    .as_ref()
                    .is_none_or(|old| old.issues != result.analysis.issues);
                if state_changed || issues_changed {
                    let message = format!("Deck {} analysis: {:?}", index + 1, result.state);
                    if result.analysis.issues.is_empty() {
                        self.logger.debug(&message);
                    } else {
                        self.logger
                            .warn(&format!("{message}: {}", result.analysis.issues.join("; ")));
                    }
                }
                tracker.analysis = Some(result.analysis);
                tracker.analysis_state = result.state;
            }
        }

        let publish_master_metadata = masterdeck_index_changed || masterdeck_track_changed;
        if publish_master_metadata || master_timing_reset {
            let empty = TrackInfo::default();
            let track = if self.masterdeck_index.value < active_decks {
                &self.track_infos[self.masterdeck_index.value].value
            } else {
                &empty
            };
            if publish_master_metadata {
                self.logger
                    .debug(&format!("Master track changed: {track:?}"));
            }
            for active in &mut self.running_modules {
                if publish_master_metadata {
                    active.module.track_changed_master(track);
                }
                active.module.time_update_master(0.0);
                active.module.phrase_changed_master("");
                active.module.next_phrase_changed_master("");
                active.module.next_phrase_in_master(0);
            }
        }

        for active in &mut self.running_modules {
            active.module.pre_update();
        }

        for (i, (tracker, td_tracker)) in (self.track_trackers[0..active_decks])
            .iter_mut()
            .zip(self.td_trackers[0..active_decks].iter_mut())
            .enumerate()
        {
            let is_master = i == self.masterdeck_index.value;
            if (is_master || self.keep_warm) && self.track_infos[i].value != TrackInfo::default() {
                let Some(res) = optional_pointer_read(tracker.update(rb, self.offset_samples, i))?
                else {
                    tracker.read_valid = false;
                    tracker.moving = false;
                    continue;
                };

                let bpm_changed = td_tracker.bpm_changed.set(res.timing_data_raw.current_bpm);
                let original_bpm_changed = res
                    .original_bpm
                    .filter(|bpm| td_tracker.original_bpm_changed.set(*bpm));
                let beat_changed = td_tracker.beat_changed.set(res.beat);
                let pos_changed = td_tracker
                    .pos_changed
                    .set(res.timing_data_raw.sample_position);
                let phrase_changed = td_tracker.phrase.set(res.phrase.clone());
                let next_phrase_changed = td_tracker.next_phrase.set(res.next_phrase.clone());
                let next_phrase_in_changed = td_tracker.next_phrase_in.set(res.next_phrase_in);

                for active in &mut self.running_modules {
                    if beat_changed {
                        active.module.beat_update(res.beat, i);
                    }
                    if pos_changed {
                        active
                            .module
                            .time_update(res.timing_data_raw.sample_position as f32 / 44100., i);
                    }
                    if bpm_changed {
                        active
                            .module
                            .bpm_changed(res.timing_data_raw.current_bpm, i);
                    }
                    if let Some(original_bpm) = original_bpm_changed {
                        active.module.original_bpm_changed(original_bpm, i);
                    }
                    if phrase_changed {
                        active.module.phrase_changed(&res.phrase, i);
                    }
                    if next_phrase_changed {
                        active.module.next_phrase_changed(&res.next_phrase, i);
                    }
                    if next_phrase_in_changed {
                        active.module.next_phrase_in(res.next_phrase_in, i);
                    }
                }

                if is_master {
                    let bpm_changed = self
                        .master_td_tracker
                        .bpm_changed
                        .set(res.timing_data_raw.current_bpm);
                    let original_bpm_changed = res
                        .original_bpm
                        .filter(|bpm| self.master_td_tracker.original_bpm_changed.set(*bpm));
                    let beat_changed = self.master_td_tracker.beat_changed.set(res.beat);
                    let pos_changed = self
                        .master_td_tracker
                        .pos_changed
                        .set(res.timing_data_raw.sample_position);
                    let phrase_changed = self.master_td_tracker.phrase.set(res.phrase);
                    let next_phrase_changed =
                        self.master_td_tracker.next_phrase.set(res.next_phrase);
                    let next_phrase_in_changed = self
                        .master_td_tracker
                        .next_phrase_in
                        .set(res.next_phrase_in);

                    for active in &mut self.running_modules {
                        if beat_changed {
                            active.module.beat_update_master(res.beat);
                        }
                        if pos_changed {
                            active.module.time_update_master(
                                res.timing_data_raw.sample_position as f32 / 44100.,
                            );
                        }
                        if bpm_changed {
                            active
                                .module
                                .bpm_changed_master(res.timing_data_raw.current_bpm);
                        }
                        if let Some(original_bpm) = original_bpm_changed {
                            active.module.original_bpm_changed_master(original_bpm);
                        }
                        if phrase_changed {
                            active
                                .module
                                .phrase_changed_master(&self.master_td_tracker.phrase.value);
                        }
                        if next_phrase_changed {
                            active.module.next_phrase_changed_master(
                                &self.master_td_tracker.next_phrase.value,
                            );
                        }
                        if next_phrase_in_changed {
                            active.module.next_phrase_in_master(res.next_phrase_in);
                        }
                    }
                }
            } else {
                tracker.read_valid = false;
                tracker.moving = false;
            }
        }

        Ok(())
    }

    pub fn report_error(&mut self, e: MemoryReadError) {
        if let Some(last) = &self.last_error {
            if e == *last {
                return;
            }
        }
        let detail = if let Some(d) = &e.detail {
            &format!(": {d}")
        } else {
            ""
        };
        match e.error_type {
            MemoryReadErrorType::NullPointer => {
                self.logger
                    .debug("Rekordbox objects are not initialised yet");
            }
            MemoryReadErrorType::ProcessNotFound => {
                self.logger.err("Rekordbox process not found!");
            }
            MemoryReadErrorType::SnapshotFailed => {
                self.logger.err(&format!("Snapshot failed{detail}"));
                self.logger.info("    Ensure Rekordbox is running!");
            }
            MemoryReadErrorType::ReadMemoryFailed => {
                self.logger.err(&format!("Read memory failed{detail}"));
                self.logger.info("    Try the following:");
                self.logger
                    .info("    - Wait for Rekordbox to start and load a track");
                self.logger.info(
                    "    - Ensure you have selected the correct Rekordbox version in the config",
                );
                self.logger
                    .info("    - Check the number of decks in the config");
                self.logger
                    .info("    - Update Phasepatch for newer Rekordbox profiles");
                self.logger.info("    If nothing works, wait for an update, or enable Debug in config and submit this entire error message on an Issue on GitHub.");
            }
        };
        if let Some(p) = &e.pointer {
            self.logger.debug(&format!("Pointer: {p}"));
        }
        if e.address != 0 {
            self.logger.debug(&format!("Address: {:X}", e.address));
        }
        self.last_error = Some(e);
    }
}

struct TrackTrackerResult {
    beat: f32,
    original_bpm: Option<f32>,
    timing_data_raw: TimingDataRaw,
    phrase: String,
    next_phrase: String,
    next_phrase_in: i32,
}

struct TransportSample {
    position: i64,
    at: Instant,
    bpm: Option<f32>,
}

struct TrackTracker {
    generation: u64,
    load_generation: u64,
    last_path: String,
    analysis: Option<Arc<TrackAnalysis>>,
    analysis_state: AnalysisState,
    sample: Option<TransportSample>,
    read_valid: bool,
    moving: bool,
    last_movement: Option<Instant>,
    discontinuity: u64,
}

impl TrackTracker {
    fn new() -> Self {
        Self {
            generation: 0,
            load_generation: 0,
            last_path: String::new(),
            analysis: None,
            analysis_state: AnalysisState::Unavailable,
            sample: None,
            read_valid: false,
            moving: false,
            last_movement: None,
            discontinuity: 0,
        }
    }

    fn observe(&mut self, sample: &TimingDataRaw, now: Instant) {
        let bpm = (sample.current_bpm.is_finite() && sample.current_bpm > 0.0)
            .then_some(sample.current_bpm);
        let valid = sample.sample_position >= 0;
        if valid {
            let discontinuity = !self.read_valid
                || self.sample.as_ref().is_some_and(|previous| {
                    let delta =
                        (sample.sample_position as f64 - previous.position as f64) / 44100.0;
                    let elapsed = now.saturating_duration_since(previous.at).as_secs_f64();
                    delta < -0.01 || delta > (elapsed * 4.0 + 0.15) || elapsed > 0.25
                });
            if discontinuity {
                self.discontinuity = self.discontinuity.wrapping_add(1);
                self.last_movement = None;
            } else if self
                .sample
                .as_ref()
                .is_some_and(|previous| sample.sample_position > previous.position)
            {
                self.last_movement = Some(now);
            }
            self.moving = self
                .last_movement
                .is_some_and(|last| now.duration_since(last) < Duration::from_millis(120));
            self.sample = Some(TransportSample {
                position: sample.sample_position,
                at: now,
                bpm,
            });
        } else {
            self.moving = false;
            self.last_movement = None;
        }
        self.read_valid = valid;
    }

    fn original_bpm_pending(&self) -> bool {
        self.analysis_state == AnalysisState::Loading
            && self
                .analysis
                .as_ref()
                .is_none_or(|analysis| analysis.grid.is_empty())
    }

    fn update(
        &mut self,
        rb: &impl RekordboxSource,
        offset_samples: i64,
        deck: usize,
    ) -> Result<TrackTrackerResult, MemoryReadError> {
        let mut td = rb.read_timing_data(deck)?;
        self.observe(&td, Instant::now());
        // Keep the legacy exported BPM fallback distinct from measured BPM.
        if !td.current_bpm.is_finite() || td.current_bpm <= 0.0 {
            td.current_bpm = 120.0;
        }
        let time_now = (td.sample_position as f64 + offset_samples as f64) / 44100.0;
        let (beat, original_bpm, beat_num) = self
            .analysis
            .as_ref()
            .and_then(|analysis| analysis.beat_at(time_now))
            .unwrap_or((0.0, 120.0, 1));
        let original_bpm = (!self.original_bpm_pending()).then_some(original_bpm);
        let (phrase, next_phrase, next_phrase_in) = self
            .analysis
            .as_ref()
            .map(|analysis| analysis.phrases_at_beat(beat_num))
            .unwrap_or(("", "", 0));
        Ok(TrackTrackerResult {
            beat,
            original_bpm,
            timing_data_raw: td,
            phrase: phrase.into(),
            next_phrase: next_phrase.into(),
            next_phrase_in,
        })
    }
}

#[cfg(test)]
#[path = "beatkeeper_tests.rs"]
mod empty_deck_tests;

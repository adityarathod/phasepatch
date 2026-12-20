use crate::config::Config;
use crate::log::ScopedLogger;
use crate::memory::MemReader;
use crate::memory::MemoryReadErrorType;
use crate::memory::MemoryReadError;
use crate::outputmodules::ModuleDefinition;
use crate::outputmodules::OutputModule;
use crate::utils::PhraseParser;
use crate::RekordboxOffsets;
use crate::offsets::MasterDeckOffset;
use crate::memory::PointerChainValue;
use binrw::BinRead;
use notify::Watcher;
use rekordcrate::anlz::{self, BeatGrid};
use std::io::Cursor;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use crate::memory::optional_pointer_read;








pub struct Rekordbox {
    masterdeck_index: MasterDeckOffset,
    current_bpms: Vec<PointerChainValue<f32>>,
    sample_positions: Vec<PointerChainValue<i64>>,
    track_infos: Vec<PointerChainValue<[u8; 200]>>,
    anlz_paths: Vec<PointerChainValue<[u8; 500]>>,
    deckcount: usize,
    phraseparser: PhraseParser,
    mem: MemReader
}

impl Rekordbox {
    fn new(offsets: RekordboxOffsets, decks: usize) -> Result<Self, MemoryReadError> {
        let mem = crate::memory::MemReader::new()?;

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
            phraseparser: PhraseParser::new(),
            mem
        })
    }

}

trait RekordboxSource {
    fn deck_count(&self) -> usize;
    fn phrase_parser(&self) -> &PhraseParser;
    fn read_timing_data(&self, deck: usize) -> Result<TimingDataRaw, MemoryReadError>;
    fn read_masterdeck_index(&self) -> Result<usize, MemoryReadError>;
    fn get_track_infos(&self) -> Result<Vec<TrackInfo>, MemoryReadError>;
    fn get_anlz_paths(&self, loaded: &[bool]) -> Result<Vec<String>, MemoryReadError>;
}

impl RekordboxSource for Rekordbox {
    fn deck_count(&self) -> usize { self.deckcount }
    fn phrase_parser(&self) -> &PhraseParser { &self.phraseparser }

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
            MasterDeckOffset::Index(pointer) => {
                Ok(optional_pointer_read(self.mem.new_value::<u8>(pointer).and_then(|value| value.read(&self.mem)))?
                    .map(usize::from).unwrap_or(usize::MAX))
            }
            MasterDeckOffset::PointerMatch { current, decks } => {
                let master = optional_pointer_read(self.mem.new_value::<usize>(current).and_then(|value| value.read(&self.mem)))?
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
                let raw = raw.into_iter()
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
                if !loaded[i] { return Ok(String::new()); }
                let Some(raw) = optional_pointer_read(self.anlz_paths[i].read(&self.mem))? else {
                    return Ok(String::new());
                };
                let raw = raw.into_iter()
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
            (0x10C0, 2, 0), (0x20C0, 2, 1), (0x40C0, 4, 3),
            (0x30C0, 2, usize::MAX), (0x90C0, 4, usize::MAX),
        ] {
            assert_eq!(match_master_pointer(master, count, |deck| {
                assert!(deck < count);
                Ok::<_, ()>(Some(objects[deck]))
            }), Ok(expected));
        }
    }

    #[test]
    fn an_empty_first_deck_does_not_hide_a_loaded_second_master() {
        assert_eq!(match_master_pointer(0x20C0, 2, |deck| {
            Ok::<_, ()>(if deck == 0 { None } else { Some(0x20C0) })
        }), Ok(1));
        assert_eq!(match_master_pointer(0x20C0, 2, |_| Ok::<_, ()>(None)), Ok(usize::MAX));
    }

    #[test]
    fn no_master_needs_no_deck_reads_and_memory_errors_propagate() {
        assert_eq!(match_master_pointer::<()>(0, 4, |_| panic!("must not read")), Ok(usize::MAX));
        assert_eq!(match_master_pointer(0x10C0, 2, |_| Err("unreadable")), Err("unreadable"));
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

pub struct BeatKeeper {
    masterdeck_index: ChangeTrackedValue<usize>,
    offset_samples: i64,
    running_modules: Vec<Box<dyn OutputModule>>,

    track_infos: Vec<ChangeTrackedValue<TrackInfo>>,
    track_trackers: Vec<TrackTracker>,

    anlz_paths: Vec<ChangeTrackedValue<String>>,
    watcher: notify::RecommendedWatcher,
    watcher_rx: mpsc::Receiver<notify::Result<notify::Event>>,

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
    pub fn start(
        offsets: RekordboxOffsets,
        modules: Vec<ModuleDefinition>,
        config: Config,
        logger: ScopedLogger,
    ) {
        let keeper_config = config.reduce_to_namespace("keeper");
        let update_rate = keeper_config.get_or_default("update_rate", 50);
        let slow_update_denominator = keeper_config.get_or_default("slow_update_every_nth", 50);

        let mut running_modules = vec![];

        logger.info("Active modules:");
        for module in modules {
            if !config.get_or_default(&format!("{}.enabled", module.config_name), false) {
                continue;
            }
            logger.info(&format!(" - {}", module.pretty_name));

            let conf = config.reduce_to_namespace(&module.config_name);
            match (module.create)(conf, ScopedLogger::new(&logger.logger, &module.pretty_name)) {
                Ok(module) => {
                    running_modules.push(module);
                }
                Err(()) => {
                    logger.err(&format!("Failed to start module {}", module.pretty_name));
                }
            }
        }

        let (watcher_tx, watcher_rx) = mpsc::channel();
        let watcher = match notify::recommended_watcher(watcher_tx){
            Ok(w) => w,
            Err(e) => {
                logger.err(&format!("Failed to create watcher: {e}"));
                return;
            }
        };

        let mut keeper = BeatKeeper {
            masterdeck_index: ChangeTrackedValue::new(0),
            offset_samples: (keeper_config.get_or_default("delay_compensation", 0.) * 44100. / 1000.) as i64,
            track_infos: vec![ChangeTrackedValue::new(Default::default()); 4],
            running_modules,
            logger: logger.clone(),
            last_error: None,
            track_trackers: (0..4).map(|_| TrackTracker::new()).collect(),
            keep_warm: keeper_config.get_or_default("keep_warm", true),
            decks: keeper_config.get_or_default("decks", 4),
            td_trackers: (0..4).map(|_| TrackingDataTracker::new()).collect(),
            master_td_tracker: TrackingDataTracker::new(),
            anlz_paths: vec![ChangeTrackedValue::new("".to_string()); 4],
            watcher,
            watcher_rx,
        };

        let mut rekordbox = None;

        let period = Duration::from_micros(1000000 / update_rate); // 50Hz
        let mut n = 0;

        logger.info("Looking for Rekordbox...");
        println!();

        loop {
            if let Some(rb) = &rekordbox {
                let update_start_time = std::time::Instant::now();
                if let Err(e) = keeper.update(rb, n == 0) {
                    keeper.report_error(e);

                    rekordbox = None;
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
                match Rekordbox::new(offsets.clone(), config.get_or_default("keeper.decks", 2)) {
                    Ok(rb) => {
                        rekordbox = Some(rb);
                        println!();
                        logger.good("Connected to Rekordbox!");
                        keeper.last_error = None;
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
        // let masterdeck_index_changed = self.masterdeck_index.set(td.masterdeck_index as usize);
        let masterdeck_index_changed = self.masterdeck_index.set(rb.read_masterdeck_index()?);
        if masterdeck_index_changed {
            self.master_td_tracker = TrackingDataTracker::new();
        }

        let mut masterdeck_track_changed = false;

        if slow_update {
            for (i, track) in rb.get_track_infos()?.into_iter().enumerate() {
                if self.track_infos[i].set(track) {
                    for module in &mut self.running_modules {
                        module.track_changed(&self.track_infos[i].value, i);
                        module.time_update(0.0, i);
                        module.phrase_changed("", i);
                        module.next_phrase_changed("", i);
                        module.next_phrase_in(0, i);
                    }
                    self.track_trackers[i] = TrackTracker::new();
                    self.track_trackers[i].track_changed = true;
                    self.td_trackers[i] = TrackingDataTracker::new();
                    if self.masterdeck_index.value == i {
                        self.master_td_tracker = TrackingDataTracker::new();
                    }
                    masterdeck_track_changed |= self.masterdeck_index.value == i;
                }
            }


            let mut anlz_file_updates = [false; 4];
            while let Ok(u) = self.watcher_rx.try_recv(){
                match u {
                    Ok(event) => {
                        if let Some(path) = event.paths.first() {
                            let path = path.to_string_lossy().replace("\\", "/");
                            if let Some(i) = self.anlz_paths.iter().position(|x| x.value == path || x.value.replace(".DAT", ".EXT") == path) {
                                anlz_file_updates[i] = true;
                            }
                        }
                    }
                    Err(e) => {
                        self.logger.err(&format!("Watcher error: {e}"));
                    }
                }
            }

            let loaded: Vec<bool> = self.track_infos[..self.decks].iter()
                .map(|track| track.value != TrackInfo::default()).collect();
            for (i, path) in rb.get_anlz_paths(&loaded)?.into_iter().enumerate() {
                // Empty metadata is authoritative during unload, even if an old path lingers.
                let path = if self.track_infos[i].value == TrackInfo::default() { String::new() } else { path };
                let retry_due = self.track_trackers[i].analysis_retry_at
                    .is_some_and(|deadline| std::time::Instant::now() >= deadline);
                if self.anlz_paths[i].value != path || anlz_file_updates[i] || self.track_trackers[i].track_changed || retry_due {
                    self.track_trackers[i].beatgrid = None;
                    self.track_trackers[i].songstructure = None;
                    self.track_trackers[i].track_changed = false;
                    self.track_trackers[i].analysis_retry_at = None;
                    if self.anlz_paths[i].value != path {
                        self.logger.debug(&format!("Deck {i} ANLZ file path changed: {path}"));

                        // Only unwatch if there was a previous path (not empty)
                        if !self.anlz_paths[i].value.is_empty() {
                            self.watcher.unwatch(std::path::Path::new(&self.anlz_paths[i].value)).unwrap_or_else(|e| {
                                self.logger.err(&format!("Deck {i}: Failed to unwatch path {}: {}", &self.anlz_paths[i].value, e));
                            });
                            self.watcher.unwatch(std::path::Path::new(&self.anlz_paths[i].value.replace(".DAT", ".EXT"))).unwrap_or_else(|e| {
                                self.logger.err(&format!("Deck {i}: Failed to unwatch path {}: {}", &self.anlz_paths[i].value.replace(".DAT", ".EXT"), e));
                            });
                        }

                        self.anlz_paths[i].set(path);

                        // Only watch if the new path is not empty
                        if !self.anlz_paths[i].value.is_empty() {
                            if let Err(e) = self.watcher.watch(std::path::Path::new(&self.anlz_paths[i].value), notify::RecursiveMode::NonRecursive) {
                                self.logger.err(&format!("Deck {i}: Failed to watch path {}: {}", &self.anlz_paths[i].value, e));
                            }
                            if let Err(e) = self.watcher.watch(std::path::Path::new(&self.anlz_paths[i].value.replace(".DAT", ".EXT")), notify::RecursiveMode::NonRecursive) {
                                self.logger.err(&format!("Deck {i}: Failed to watch path {}: {}", &self.anlz_paths[i].value.replace(".DAT", ".EXT"), e));
                            }
                        }
                    }

                    if self.anlz_paths[i].value.is_empty() {
                        continue;
                    }

                    // Analysis may appear after a streaming track is loaded; retry without
                    // keeping the previous track's grid or requiring an eject/reload.
                    self.track_trackers[i].analysis_retry_at = Some(std::time::Instant::now() + Duration::from_secs(1));
                    let Ok(bytes) = std::fs::read(&self.anlz_paths[i].value) else {
                        self.logger.err(&format!("Failed to read anlz file for deck {i}: {}", &self.anlz_paths[i].value));
                        self.logger.debug("Analysis is not ready; retrying in one second.");
                        continue;
                    };
                    let mut reader = Cursor::new(bytes);
                    let anlz = match rekordcrate::anlz::ANLZ::read(&mut reader){
                        Ok(a) => a,
                        Err(e) => {
                            self.logger.err(&format!("Failed to parse DAT file for song {}, path {}: {e}", &self.track_infos[i].value.title, &self.anlz_paths[i].value));
                            continue;
                        }
                    };
                    for section in anlz.sections {
                        #[allow(clippy::single_match)]
                        match section.content {
                            anlz::Content::BeatGrid(grid) => {
                                self.track_trackers[i].beatgrid = Some(grid);
                            }
                            _ => (),
                        }
                    }

                    let bytes = match std::fs::read(self.anlz_paths[i].value.replace(".DAT", ".EXT")) {
                        Ok(b) => b,
                        Err(e) => {
                            self.logger.err(&format!("Failed to read EXT file for song {}, path {}: {e}", &self.track_infos[i].value.title, &self.anlz_paths[i].value));
                            continue;
                        }
                    };

                    let mut reader = Cursor::new(bytes);
                    let anlz = match rekordcrate::anlz::ANLZ::read(&mut reader) {
                        Ok(a) => a,
                        Err(e) => {
                            self.logger.err(&format!("Failed to parse EXT file for song {}, path {}: {e}", &self.track_infos[i].value.title, &self.anlz_paths[i].value.replace(".DAT", ".EXT")));
                            continue;
                        }
                    };
                    for section in anlz.sections {
                        #[allow(clippy::single_match)]
                        match section.content {
                            anlz::Content::SongStructure(phrases) => {
                                self.track_trackers[i].songstructure = Some(phrases.data);
                            }
                            _ => (),
                        }
                    }
                    self.track_trackers[i].analysis_retry_at = None;
                    if retry_due {
                        // Initial registration can fail while a streaming analysis file
                        // is still being created. Resume watching once it is readable.
                        for path in [&self.anlz_paths[i].value, &self.anlz_paths[i].value.replace(".DAT", ".EXT")] {
                            if let Err(error) = self.watcher.watch(std::path::Path::new(path), notify::RecursiveMode::NonRecursive) {
                                self.logger.debug(&format!("Deck {i}: analysis watch unavailable: {error}"));
                            }
                        }
                    }
                }
            }
            for module in &mut self.running_modules {
                module.slow_update();
            }
        }


        if masterdeck_index_changed || masterdeck_track_changed {
            let empty = TrackInfo::default();
            let track = if self.masterdeck_index.value < rb.deck_count() {
                &self.track_infos[self.masterdeck_index.value].value
            } else {
                &empty
            };
            self.logger
                .debug(&format!("Master track changed: {track:?}"));
            for module in &mut self.running_modules {
                module.track_changed_master(track);
                module.time_update_master(0.0);
                module.phrase_changed_master("");
                module.next_phrase_changed_master("");
                module.next_phrase_in_master(0);
            }
        }

        // let mut tracker_data = None;

        for module in &mut self.running_modules {
            module.pre_update();
        }

        for (i, (tracker, td_tracker)) in (self.track_trackers[0..self.decks])
            .iter_mut()
            .zip(self.td_trackers[0..self.decks].iter_mut())
            .enumerate()
        {
            let is_master = i == self.masterdeck_index.value;
            if (is_master || self.keep_warm) && self.track_infos[i].value != TrackInfo::default() {
                let Some(res) = optional_pointer_read(tracker.update(rb, self.offset_samples, i))? else {
                    continue;
                };

                let bpm_changed = td_tracker.bpm_changed.set(res.timing_data_raw.current_bpm);
                let original_bpm_changed = td_tracker.original_bpm_changed.set(res.original_bpm);
                let beat_changed = td_tracker.beat_changed.set(res.beat);
                let pos_changed = td_tracker.pos_changed.set(res.timing_data_raw.sample_position);
                let phrase_changed = td_tracker.phrase.set(res.phrase.clone());
                let next_phrase_changed = td_tracker.next_phrase.set(res.next_phrase.clone());
                let next_phrase_in_changed = td_tracker.next_phrase_in.set(res.next_phrase_in);

                for module in &mut self.running_modules {
                    if beat_changed {
                        module.beat_update(res.beat, i);
                    }
                    if pos_changed {
                        module.time_update(res.timing_data_raw.sample_position as f32 / 44100., i);
                    }
                    if bpm_changed {
                        module.bpm_changed(res.timing_data_raw.current_bpm, i);
                    }
                    if original_bpm_changed {
                        module.original_bpm_changed(res.original_bpm, i);
                    }
                    if phrase_changed {
                        module.phrase_changed(&res.phrase, i);
                    }
                    if next_phrase_changed {
                        module.next_phrase_changed(&res.next_phrase, i);
                    }
                    if next_phrase_in_changed {
                        module.next_phrase_in(res.next_phrase_in, i);
                    }
                }

                if is_master {
                    let bpm_changed = self
                        .master_td_tracker
                        .bpm_changed
                        .set(res.timing_data_raw.current_bpm);
                    let original_bpm_changed = self
                        .master_td_tracker
                        .original_bpm_changed
                        .set(res.original_bpm);
                    let beat_changed = self.master_td_tracker.beat_changed.set(res.beat);
                    let pos_changed = self
                        .master_td_tracker
                        .pos_changed
                        .set(res.timing_data_raw.sample_position);
                    let phrase_changed = self
                        .master_td_tracker
                        .phrase
                        .set(res.phrase);
                    let next_phrase_changed = self
                        .master_td_tracker
                        .next_phrase
                        .set(res.next_phrase);
                    let next_phrase_in_changed = self
                        .master_td_tracker
                        .next_phrase_in
                        .set(res.next_phrase_in);


                    for module in &mut self.running_modules {
                        if beat_changed {
                            module.beat_update_master(res.beat);
                        }
                        if pos_changed {
                            module.time_update_master(
                                res.timing_data_raw.sample_position as f32 / 44100.,
                            );
                        }
                        if bpm_changed {
                            module.bpm_changed_master(res.timing_data_raw.current_bpm);
                        }
                        if original_bpm_changed {
                            module.original_bpm_changed_master(res.original_bpm);
                        }
                        if phrase_changed {
                            module.phrase_changed_master(&self.master_td_tracker.phrase.value);
                        }
                        if next_phrase_changed {
                            module.next_phrase_changed_master(&self.master_td_tracker.next_phrase.value);
                        }
                        if next_phrase_in_changed {
                            module.next_phrase_in_master(res.next_phrase_in);
                        }
                    }
                }
            }
        }



        Ok(())
    }

    fn report_error(&mut self, e: MemoryReadError) {
        if let Some(last) = &self.last_error {
            if e == *last {
                return;
            }
        }
        let detail = if let Some(d) = &e.detail{
            &format!(": {d}")
        }else{
            ""
        };
        match e.error_type {
            MemoryReadErrorType::NullPointer => {
                self.logger.debug("Rekordbox objects are not initialised yet");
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
                self.logger.info("    - Wait for Rekordbox to start and load a track");
                self.logger.info("    - Ensure you have selected the correct Rekordbox version in the config");
                self.logger.info("    - Check the number of decks in the config");
                self.logger.info("    - Update the offsets and program");
                // self.logger.info("    - NOTE: Memory offsets from Windows may not work on macOS");
                self.logger.info("    If nothing works, wait for an update, or enable Debug in config and submit this entire error message on an Issue on GitHub.");
            }
            MemoryReadErrorType::WriteMemoryFailed => {
                // Should not happen as no memory is ever written
                self.logger.err(&format!("Write memory failed{detail}"));
                self.logger.err("This error should never happen - if it does, something is wrong");
            }
            MemoryReadErrorType::ModuleNotFound => {
                self.logger.err(&format!("Module not found: {detail}"));
                self.logger.err("This new exciting error has never been seen before! Please report this on GitHub!");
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
    original_bpm: f32,
    timing_data_raw: TimingDataRaw,
    phrase: String,
    next_phrase: String,
    next_phrase_in: i32,
}

struct TrackTracker {
    track_changed: bool, // External flag to indicate that the track has changed
    beatgrid: Option<BeatGrid>,
    songstructure: Option<rekordcrate::anlz::SongStructureData>,
    analysis_retry_at: Option<std::time::Instant>,
}

impl TrackTracker {
    fn new() -> Self {
        Self {
            track_changed: false,
            beatgrid: None,
            songstructure: None,
            analysis_retry_at: None,
        }
    }

    fn update(
        &mut self,
        rb: &impl RekordboxSource,
        offset_samples: i64,
        deck: usize,
    ) -> Result<TrackTrackerResult, MemoryReadError> {
        let mut td = rb.read_timing_data(deck)?;
        if td.current_bpm == 0.0 {
            td.current_bpm = 120.0;
        }

        

        let mut beat = 0.0;
        let mut original_bpm = 120.0;

        let time_now = (td.sample_position + offset_samples) as f32 / 44100.;
        let mut beat_idx: usize = 0;
        if let Some(grid) = self.beatgrid.as_ref().filter(|grid| !grid.beats.is_empty()) {
            for gridbeat in grid.beats.iter() {
                if gridbeat.time as f32 / 1000. >= time_now {
                    break;
                }
                beat_idx += 1;
            }
            beat_idx = beat_idx.saturating_sub(1);
            let gridbeat = &grid.beats[beat_idx];
            // println!("{} - {}", time, time_now);
            let remainder = time_now - gridbeat.time as f32 / 1000.;
            original_bpm = gridbeat.tempo as f32 / 100.0;
            let spb = 1. / (gridbeat.tempo as f32 / 100. / 60.0);

            let b = (gridbeat.beat_number + 3) % 4;
            // println!("{b} {idx}");
            beat = b as f32 + remainder / spb;
        }


        let beat_num = beat_idx + 1;

        let mut tout = TrackTrackerResult {
            beat,
            original_bpm,
            timing_data_raw: td,
            phrase: "".to_string(),
            next_phrase: "".to_string(),
            next_phrase_in: 0,
        };

        let mut phrase_idx: usize = 0;
        if let Some(songstructure) = self.songstructure.as_ref().filter(|structure| !structure.phrases.is_empty()) {
            // println!("Song structure: {:?}", songstructure);
            for phrase in songstructure.phrases.iter() {
                // println!("beat {} / {beat_idx}", phrase.beat);
                if phrase.beat as usize > beat_num {
                    break;
                }
                phrase_idx += 1;
            }
            phrase_idx = phrase_idx.saturating_sub(1);
            // println!("{phrase_idx} {beat_idx} {:?}", &songstructure.phrases[phrase_idx].kind);
            // println!("Phrase: {beat_num} {}", rb.phrase_parser().get_phrase_name(&songstructure.mood, &songstructure.phrases[phrase_idx]));
            tout.phrase = rb.phrase_parser().get_phrase_name(&songstructure.mood, &songstructure.phrases[phrase_idx]);
            if phrase_idx + 1 < songstructure.phrases.len() {
                let next_phrase = &songstructure.phrases[phrase_idx + 1];
                let next_phrase_in = next_phrase.beat as i32 - beat_num as i32;
                tout.next_phrase = rb.phrase_parser().get_phrase_name(&songstructure.mood, next_phrase);
                tout.next_phrase_in = next_phrase_in;
                // println!("{}: {next_phrase_in}", rb.phrase_parser().get_phrase_name(&songstructure.mood, next_phrase));
            }
        }

        Ok(tout)
    }
}

#[cfg(test)]
#[path = "beatkeeper_tests.rs"]
mod empty_deck_tests;

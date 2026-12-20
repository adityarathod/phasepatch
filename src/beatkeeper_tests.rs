use super::*;
use crate::log::Logger;
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Debug, PartialEq)]
enum Event {
    Track(usize, String),
    MasterTrack(String),
    Time(usize, f32),
    MasterTime(f32),
    Bpm(usize, f32),
    MasterBpm(f32),
    Phrase(usize, String),
    MasterPhrase(String),
    PreUpdate,
}

struct RecordingOutput(Rc<RefCell<Vec<Event>>>);
impl OutputModule for RecordingOutput {
    fn track_changed(&mut self, track: &TrackInfo, deck: usize) {
        self.0.borrow_mut().push(Event::Track(deck, track.title.clone()));
    }
    fn track_changed_master(&mut self, track: &TrackInfo) {
        self.0.borrow_mut().push(Event::MasterTrack(track.title.clone()));
    }
    fn time_update(&mut self, time: f32, deck: usize) {
        self.0.borrow_mut().push(Event::Time(deck, time));
    }
    fn time_update_master(&mut self, time: f32) {
        self.0.borrow_mut().push(Event::MasterTime(time));
    }
    fn bpm_changed(&mut self, bpm: f32, deck: usize) {
        self.0.borrow_mut().push(Event::Bpm(deck, bpm));
    }
    fn bpm_changed_master(&mut self, bpm: f32) {
        self.0.borrow_mut().push(Event::MasterBpm(bpm));
    }
    fn phrase_changed(&mut self, phrase: &str, deck: usize) {
        self.0.borrow_mut().push(Event::Phrase(deck, phrase.into()));
    }
    fn phrase_changed_master(&mut self, phrase: &str) {
        self.0.borrow_mut().push(Event::MasterPhrase(phrase.into()));
    }
    fn pre_update(&mut self) { self.0.borrow_mut().push(Event::PreUpdate); }
}

struct FakeRekordbox {
    tracks: Vec<TrackInfo>,
    paths: Vec<String>,
    master: usize,
    samples: [i64; 2],
    metadata_error: Option<MemoryReadError>,
    timing_errors: [Option<MemoryReadError>; 2],
    timing_reads: RefCell<Vec<usize>>,
    analysis_masks: RefCell<Vec<Vec<bool>>>,
    phrase_parser: PhraseParser,
}

impl FakeRekordbox {
    fn empty() -> Self {
        Self {
            tracks: vec![TrackInfo::default(); 2],
            paths: vec![String::new(); 2],
            master: usize::MAX,
            samples: [44100; 2],
            metadata_error: None,
            timing_errors: [None, None],
            timing_reads: RefCell::new(Vec::new()),
            analysis_masks: RefCell::new(Vec::new()),
            phrase_parser: PhraseParser::new(),
        }
    }
    fn load(&mut self, deck: usize, title: &str) {
        self.tracks[deck] = TrackInfo {
            title: title.into(), artist: "artist".into(), album: String::new(),
        };
        self.master = deck;
    }
}

impl RekordboxSource for FakeRekordbox {
    fn deck_count(&self) -> usize { self.tracks.len() }
    fn phrase_parser(&self) -> &PhraseParser { &self.phrase_parser }
    fn read_timing_data(&self, deck: usize) -> Result<TimingDataRaw, MemoryReadError> {
        self.timing_reads.borrow_mut().push(deck);
        if let Some(error) = &self.timing_errors[deck] { return Err(error.clone()); }
        assert_ne!(self.tracks[deck], TrackInfo::default(), "read an empty deck");
        Ok(TimingDataRaw { current_bpm: 128.0 + deck as f32, sample_position: self.samples[deck] })
    }
    fn read_masterdeck_index(&self) -> Result<usize, MemoryReadError> { Ok(self.master) }
    fn get_track_infos(&self) -> Result<Vec<TrackInfo>, MemoryReadError> {
        if let Some(error) = &self.metadata_error { return Err(error.clone()); }
        Ok(self.tracks.clone())
    }
    fn get_anlz_paths(&self, loaded: &[bool]) -> Result<Vec<String>, MemoryReadError> {
        let expected: Vec<_> = self.tracks.iter().map(|track| *track != TrackInfo::default()).collect();
        assert_eq!(loaded, expected, "analysis must only be queried for loaded decks");
        self.analysis_masks.borrow_mut().push(loaded.to_vec());
        Ok(self.paths.iter().zip(loaded).map(|(path, loaded)| {
            if *loaded { path.clone() } else { String::new() }
        }).collect())
    }
}

fn keeper_fixture() -> (BeatKeeper, Rc<RefCell<Vec<Event>>>) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let (tx, rx) = mpsc::channel();
    let logger = ScopedLogger::new(&Rc::new(Logger::new(false)), "empty-deck test");
    let keeper = BeatKeeper {
        masterdeck_index: ChangeTrackedValue::new(usize::MAX),
        offset_samples: 0,
        running_modules: vec![Box::new(RecordingOutput(events.clone()))],
        track_infos: vec![ChangeTrackedValue::new(TrackInfo::default()); 4],
        track_trackers: (0..4).map(|_| TrackTracker::new()).collect(),
        anlz_paths: vec![ChangeTrackedValue::new(String::new()); 4],
        watcher: notify::recommended_watcher(tx).unwrap(),
        watcher_rx: rx,
        logger,
        last_error: None,
        keep_warm: true,
        decks: 2,
        td_trackers: (0..4).map(|_| TrackingDataTracker::new()).collect(),
        master_td_tracker: TrackingDataTracker::new(),
    };
    (keeper, events)
}

fn read_error(kind: MemoryReadErrorType) -> MemoryReadError {
    MemoryReadError { pointer: None, address: 0x1234, detail: Some("test read failure".into()), error_type: kind }
}

fn cached_grid() -> BeatGrid {
    let mut bytes = vec![0; 12];
    bytes[11] = 1;
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&19000u16.to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    BeatGrid::read_be(&mut Cursor::new(bytes)).unwrap()
}

fn cached_structure() -> rekordcrate::anlz::SongStructureData {
    let mut bytes = vec![0; 14];
    bytes[1] = 1; // high mood, no phrase entries
    rekordcrate::anlz::SongStructureData::read_be_args(&mut Cursor::new(bytes), (0,)).unwrap()
}

#[test]
fn either_empty_deck_does_not_interrupt_the_other_deck() {
    for loaded in 0..2 {
        let (mut keeper, events) = keeper_fixture();
        let mut rb = FakeRekordbox::empty();
        rb.load(loaded, "loaded track");
        keeper.update(&rb, true).unwrap();
        assert_eq!(*rb.timing_reads.borrow(), vec![loaded]);
        let events = events.borrow();
        assert!(events.contains(&Event::Track(loaded, "loaded track".into())));
        assert!(events.contains(&Event::Time(loaded, 1.0)));
        assert!(events.contains(&Event::Bpm(loaded, 128.0 + loaded as f32)));
        assert!(events.contains(&Event::MasterTime(1.0)));
        assert!(events.contains(&Event::MasterTrack("loaded track".into())));
        assert!(!events.iter().any(|e| matches!(e, Event::Bpm(deck, _) if *deck != loaded)));
    }
}

#[test]
fn both_empty_decks_still_run_housekeeping_without_fake_timing() {
    let (mut keeper, events) = keeper_fixture();
    let rb = FakeRekordbox::empty();
    keeper.update(&rb, true).unwrap();
    keeper.update(&rb, false).unwrap();
    assert!(rb.timing_reads.borrow().is_empty());
    assert_eq!(*rb.analysis_masks.borrow(), vec![vec![false, false]]);
    assert_eq!(*events.borrow(), vec![Event::PreUpdate, Event::PreUpdate]);
}

#[test]
fn unload_and_reload_clear_old_analysis_even_without_a_master() {
    let (mut keeper, events) = keeper_fixture();
    let mut rb = FakeRekordbox::empty();
    rb.load(0, "old track");
    keeper.update(&rb, true).unwrap();
    keeper.track_trackers[0].beatgrid = Some(cached_grid());
    keeper.track_trackers[0].songstructure = Some(cached_structure());
    keeper.anlz_paths[0].value = "/unused-test-analysis.DAT".into();
    rb.paths[0] = "/unused-test-analysis.DAT".into();
    events.borrow_mut().clear();

    rb.tracks[0] = TrackInfo::default();
    rb.master = usize::MAX;
    keeper.update(&rb, true).unwrap();
    assert!(keeper.track_trackers[0].beatgrid.is_none());
    assert!(keeper.track_trackers[0].songstructure.is_none());
    assert!(keeper.anlz_paths[0].value.is_empty());
    assert!(events.borrow().contains(&Event::Track(0, String::new())));
    assert!(events.borrow().contains(&Event::MasterTrack(String::new())));
    assert!(events.borrow().contains(&Event::Time(0, 0.0)));
    assert!(events.borrow().contains(&Event::MasterTime(0.0)));
    assert!(events.borrow().contains(&Event::Phrase(0, String::new())));
    assert!(events.borrow().contains(&Event::MasterPhrase(String::new())));
    assert!(!events.borrow().iter().any(|e| matches!(e, Event::Time(_, t) | Event::MasterTime(t) if *t != 0.0)));

    events.borrow_mut().clear();
    rb.paths[0].clear(); // next track's analysis has not appeared yet
    rb.load(0, "new track");
    keeper.update(&rb, true).unwrap();
    assert!(events.borrow().contains(&Event::Track(0, "new track".into())));
    assert!(events.borrow().contains(&Event::Time(0, 1.0)), "same position must be resent after reload");
    assert!(events.borrow().contains(&Event::MasterBpm(128.0)));
    assert!(keeper.track_trackers[0].beatgrid.is_none());
    assert!(keeper.track_trackers[0].songstructure.is_none());
}

#[test]
fn disappearing_analysis_path_clears_cached_analysis_without_unloading_track() {
    let (mut keeper, events) = keeper_fixture();
    let mut rb = FakeRekordbox::empty();
    rb.load(1, "still loaded");
    keeper.update(&rb, true).unwrap();
    keeper.track_trackers[1].beatgrid = Some(cached_grid());
    keeper.track_trackers[1].songstructure = Some(cached_structure());
    keeper.anlz_paths[1].value = "/unused-test-analysis.DAT".into();
    events.borrow_mut().clear();
    keeper.update(&rb, true).unwrap();
    assert!(keeper.track_trackers[1].beatgrid.is_none());
    assert!(keeper.track_trackers[1].songstructure.is_none());
    assert!(keeper.anlz_paths[1].value.is_empty());
    assert_eq!(keeper.track_infos[1].value.title, "still loaded");
    assert!(!events.borrow().contains(&Event::Track(1, String::new())));
}

#[test]
fn null_timing_is_local_but_real_read_errors_still_surface() {
    let (mut keeper, events) = keeper_fixture();
    let mut rb = FakeRekordbox::empty();
    rb.load(0, "loading track");
    rb.load(1, "working track");
    rb.timing_errors[0] = Some(read_error(MemoryReadErrorType::NullPointer));
    keeper.update(&rb, true).unwrap();
    assert!(events.borrow().contains(&Event::Time(1, 1.0)));
    assert!(!events.borrow().iter().any(|e| matches!(e, Event::Time(0, t) if *t != 0.0)));

    let error = read_error(MemoryReadErrorType::ReadMemoryFailed);
    rb.timing_errors[0] = Some(error.clone());
    assert_eq!(keeper.update(&rb, false), Err(error.clone()));
    rb.timing_errors[0] = None;
    rb.metadata_error = Some(error.clone());
    assert_eq!(keeper.update(&rb, true), Err(error));
}

#[test]
fn replacing_a_track_paused_at_zero_clears_the_previous_client_position() {
    let (mut keeper, events) = keeper_fixture();
    let mut rb = FakeRekordbox::empty();
    rb.load(0, "old track");
    keeper.update(&rb, true).unwrap();
    events.borrow_mut().clear();
    rb.load(0, "paused replacement");
    rb.samples[0] = 0;
    keeper.update(&rb, true).unwrap();
    let events = events.borrow();
    assert!(events.contains(&Event::Track(0, "paused replacement".into())));
    assert!(events.contains(&Event::MasterTrack("paused replacement".into())));
    assert!(events.contains(&Event::Time(0, 0.0)));
    assert!(events.contains(&Event::MasterTime(0.0)));
    assert!(!events.iter().any(|e| matches!(e, Event::Time(_, t) | Event::MasterTime(t) if *t != 0.0)));
}

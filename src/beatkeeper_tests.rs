use super::*;
use crate::log::Logger;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Debug, PartialEq)]
enum Event {
    Track(usize, String),
    MasterTrack(String),
    Time(usize, f32),
    MasterTime(f32),
    Bpm(usize, f32),
    MasterBpm(f32),
    OriginalBpm(usize, f32),
    MasterOriginalBpm(f32),
    Phrase(usize, String),
    MasterPhrase(String),
    PreUpdate,
}

struct RecordingOutput(Rc<RefCell<Vec<Event>>>);
impl OutputModule for RecordingOutput {
    fn track_changed(&mut self, track: &TrackInfo, deck: usize) {
        self.0
            .borrow_mut()
            .push(Event::Track(deck, track.title.clone()));
    }
    fn track_changed_master(&mut self, track: &TrackInfo) {
        self.0
            .borrow_mut()
            .push(Event::MasterTrack(track.title.clone()));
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
    fn original_bpm_changed(&mut self, bpm: f32, deck: usize) {
        self.0.borrow_mut().push(Event::OriginalBpm(deck, bpm));
    }
    fn original_bpm_changed_master(&mut self, bpm: f32) {
        self.0.borrow_mut().push(Event::MasterOriginalBpm(bpm));
    }
    fn phrase_changed(&mut self, phrase: &str, deck: usize) {
        self.0.borrow_mut().push(Event::Phrase(deck, phrase.into()));
    }
    fn phrase_changed_master(&mut self, phrase: &str) {
        self.0.borrow_mut().push(Event::MasterPhrase(phrase.into()));
    }
    fn pre_update(&mut self) {
        self.0.borrow_mut().push(Event::PreUpdate);
    }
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
        }
    }
    fn load(&mut self, deck: usize, title: &str) {
        self.tracks[deck] = TrackInfo {
            title: title.into(),
            artist: "artist".into(),
            album: String::new(),
        };
        self.master = deck;
    }
}

impl RekordboxSource for FakeRekordbox {
    fn deck_count(&self) -> usize {
        self.tracks.len()
    }
    fn read_timing_data(&self, deck: usize) -> Result<TimingDataRaw, MemoryReadError> {
        self.timing_reads.borrow_mut().push(deck);
        if let Some(error) = &self.timing_errors[deck] {
            return Err(error.clone());
        }
        assert_ne!(
            self.tracks[deck],
            TrackInfo::default(),
            "read an empty deck"
        );
        Ok(TimingDataRaw {
            current_bpm: 128.0 + deck as f32,
            sample_position: self.samples[deck],
        })
    }
    fn read_masterdeck_index(&self) -> Result<usize, MemoryReadError> {
        Ok(self.master)
    }
    fn get_track_infos(&self) -> Result<Vec<TrackInfo>, MemoryReadError> {
        if let Some(error) = &self.metadata_error {
            return Err(error.clone());
        }
        Ok(self.tracks.clone())
    }
    fn get_anlz_paths(&self, loaded: &[bool]) -> Result<Vec<String>, MemoryReadError> {
        let expected: Vec<_> = self
            .tracks
            .iter()
            .map(|track| *track != TrackInfo::default())
            .collect();
        assert_eq!(
            loaded, expected,
            "analysis must only be queried for loaded decks"
        );
        self.analysis_masks.borrow_mut().push(loaded.to_vec());
        Ok(self
            .paths
            .iter()
            .zip(loaded)
            .map(
                |(path, loaded)| {
                    if *loaded {
                        path.clone()
                    } else {
                        String::new()
                    }
                },
            )
            .collect())
    }
}

fn keeper_fixture() -> (BeatKeeper, Rc<RefCell<Vec<Event>>>) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let logger = ScopedLogger::new(&Arc::new(Logger::new(false)), "empty-deck test");
    let config = Config::from_map(Default::default(), logger.clone());
    let mut keeper = BeatKeeper::new(&config, logger).unwrap();
    keeper.insert_module(
        "test".into(),
        Box::new(RecordingOutput(events.clone())),
        false,
    );
    (keeper, events)
}

fn read_error(kind: MemoryReadErrorType) -> MemoryReadError {
    MemoryReadError {
        pointer: None,
        address: 0x1234,
        detail: Some("test read failure".into()),
        error_type: kind,
    }
}

fn cached_analysis() -> Arc<TrackAnalysis> {
    let mut analysis = TrackAnalysis::default();
    analysis.grid = vec![crate::analysis::BeatMarker {
        time: 0.0,
        number: 1,
        bpm: 190.0,
    }]
    .into();
    Arc::new(analysis)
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
        assert!(!events
            .iter()
            .any(|e| matches!(e, Event::Bpm(deck, _) if *deck != loaded)));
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
    keeper.track_trackers[0].analysis = Some(cached_analysis());
    keeper.anlz_paths[0].value = "/unused-test-analysis.DAT".into();
    rb.paths[0] = "/unused-test-analysis.DAT".into();
    events.borrow_mut().clear();

    rb.tracks[0] = TrackInfo::default();
    rb.master = usize::MAX;
    keeper.update(&rb, true).unwrap();
    assert!(keeper.track_trackers[0].analysis.is_none());
    assert!(keeper.anlz_paths[0].value.is_empty());
    assert!(events.borrow().contains(&Event::Track(0, String::new())));
    assert!(events.borrow().contains(&Event::MasterTrack(String::new())));
    assert!(events.borrow().contains(&Event::Time(0, 0.0)));
    assert!(events.borrow().contains(&Event::MasterTime(0.0)));
    assert!(events.borrow().contains(&Event::Phrase(0, String::new())));
    assert!(events
        .borrow()
        .contains(&Event::MasterPhrase(String::new())));
    assert!(!events
        .borrow()
        .iter()
        .any(|e| matches!(e, Event::Time(_, t) | Event::MasterTime(t) if *t != 0.0)));

    events.borrow_mut().clear();
    rb.paths[0].clear(); // next track's analysis has not appeared yet
    rb.load(0, "new track");
    keeper.update(&rb, true).unwrap();
    assert!(events
        .borrow()
        .contains(&Event::Track(0, "new track".into())));
    assert!(
        events.borrow().contains(&Event::Time(0, 1.0)),
        "same position must be resent after reload"
    );
    assert!(events.borrow().contains(&Event::MasterBpm(128.0)));
    assert!(keeper.track_trackers[0].analysis.is_none());
}

#[test]
fn disappearing_analysis_path_clears_cached_analysis_without_unloading_track() {
    let (mut keeper, events) = keeper_fixture();
    let mut rb = FakeRekordbox::empty();
    rb.load(1, "still loaded");
    keeper.update(&rb, true).unwrap();
    keeper.track_trackers[1].analysis = Some(cached_analysis());
    keeper.anlz_paths[1].value = "/unused-test-analysis.DAT".into();
    events.borrow_mut().clear();
    keeper.update(&rb, true).unwrap();
    assert!(keeper.track_trackers[1].analysis.is_none());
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
    assert!(!events
        .borrow()
        .iter()
        .any(|e| matches!(e, Event::Time(0, t) if *t != 0.0)));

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
    assert!(!events
        .iter()
        .any(|e| matches!(e, Event::Time(_, t) | Event::MasterTime(t) if *t != 0.0)));
}

#[test]
fn snapshots_distinguish_raw_and_compensated_time_and_invalidate_stale_reads() {
    let (mut keeper, _) = keeper_fixture();
    let mut rb = FakeRekordbox::empty();
    rb.load(0, "first");
    rb.load(1, "second");
    rb.master = 0;
    keeper.offset_samples = 22050;
    keeper.update(&rb, true).unwrap();
    let frames = keeper.deck_snapshots();
    assert_eq!(frames[0].raw_position, Some(1.0));
    assert_eq!(frames[0].output_position, Some(1.5));
    assert_eq!(frames[0].measured_bpm, Some(128.0));
    assert!(frames[1].raw_position.is_some());
    assert_eq!(keeper.master_deck(), Some(0));

    keeper.offset_samples = -22050;
    keeper.keep_warm = false;
    keeper.update(&rb, false).unwrap();
    let frames = keeper.deck_snapshots();
    assert_eq!(frames[0].output_position, Some(0.5));
    assert_eq!(frames[1].raw_position, None);
    assert_eq!(frames[1].measured_bpm, None);

    rb.timing_errors[0] = Some(read_error(MemoryReadErrorType::NullPointer));
    keeper.update(&rb, false).unwrap();
    assert_eq!(keeper.deck_snapshots()[0].raw_position, None);
    let epoch = keeper.connection_epoch();
    keeper.reset_playback_state();
    assert_ne!(keeper.connection_epoch(), epoch);
    assert_eq!(keeper.available_decks(), 0);
    assert_eq!(keeper.master_deck(), None);
    assert!(keeper.deck_snapshots().iter().all(|deck| {
        !deck.loaded && !deck.available && deck.raw_position.is_none() && deck.analysis.is_none()
    }));
}

#[test]
fn late_path_does_not_create_a_duplicate_track_generation() {
    let (mut keeper, events) = keeper_fixture();
    let mut rb = FakeRekordbox::empty();
    rb.load(0, "streaming track");
    keeper.update(&rb, true).unwrap();
    let generation = keeper.deck_snapshots()[0].generation;
    events.borrow_mut().clear();
    rb.paths[0] = "/unknown-analysis/ANLZ0000.DAT".into();
    keeper.update(&rb, true).unwrap();
    assert_eq!(keeper.deck_snapshots()[0].generation, generation);
    assert!(!events
        .borrow()
        .iter()
        .any(|event| matches!(event, Event::MasterTrack(_))));
    rb.paths[0] = "/new-path/ANLZ0000.DAT".into();
    keeper.update(&rb, true).unwrap();
    assert_ne!(keeper.deck_snapshots()[0].generation, generation);
}

#[test]
fn transport_observes_motion_and_discontinuities_without_claiming_play_state() {
    let mut tracker = TrackTracker::new();
    let now = Instant::now();
    for (millis, position) in [(0, 44100), (10, 44541), (20, 44982)] {
        tracker.observe(
            &TimingDataRaw {
                current_bpm: 128.0,
                sample_position: position,
            },
            now + Duration::from_millis(millis),
        );
    }
    assert!(tracker.moving);
    let discontinuity = tracker.discontinuity;
    tracker.observe(
        &TimingDataRaw {
            current_bpm: 128.0,
            sample_position: 22050,
        },
        now + Duration::from_millis(30),
    );
    assert!(!tracker.moving);
    assert_ne!(tracker.discontinuity, discontinuity);
    tracker.observe(
        &TimingDataRaw {
            current_bpm: 128.0,
            sample_position: 22491,
        },
        now + Duration::from_millis(40),
    );
    assert!(tracker.moving);
    for millis in (50..=180).step_by(10) {
        tracker.observe(
            &TimingDataRaw {
                current_bpm: 128.0,
                sample_position: 22491,
            },
            now + Duration::from_millis(millis),
        );
    }
    assert!(!tracker.moving);
}

#[test]
fn asynchronous_analysis_defers_original_bpm_and_replays_only_resolved_values() {
    let (mut keeper, events) = keeper_fixture();
    let mut rb = FakeRekordbox::empty();
    rb.load(0, "loading");
    keeper.track_infos[0].value = rb.tracks[0].clone();
    keeper.track_trackers[0].analysis_state = AnalysisState::Loading;

    let saw_original_bpm = |event: &Event| {
        matches!(
            event,
            Event::OriginalBpm(_, _) | Event::MasterOriginalBpm(_)
        )
    };
    keeper.update(&rb, false).unwrap();
    assert!(!events.borrow().iter().any(saw_original_bpm));
    keeper.replay_state_to_module("test", &mut RecordingOutput(events.clone()));
    assert!(!events.borrow().iter().any(saw_original_bpm));

    keeper.track_trackers[0].analysis = Some(cached_analysis());
    keeper.track_trackers[0].analysis_state = AnalysisState::Partial;
    keeper.update(&rb, false).unwrap();
    assert!(events.borrow().contains(&Event::OriginalBpm(0, 190.0)));
    assert!(events.borrow().contains(&Event::MasterOriginalBpm(190.0)));
    events.borrow_mut().clear();
    keeper.update(&rb, false).unwrap();
    assert!(!events.borrow().iter().any(saw_original_bpm));
    keeper.replay_state_to_module("test", &mut RecordingOutput(events.clone()));
    assert!(events.borrow().contains(&Event::OriginalBpm(0, 190.0)));
    assert!(events.borrow().contains(&Event::MasterOriginalBpm(190.0)));

    // Once the loader resolves with no grid, retain the exporter's original
    // fallback rather than withholding original BPM forever.
    events.borrow_mut().clear();
    keeper.track_trackers[0].analysis = None;
    keeper.track_trackers[0].analysis_state = AnalysisState::Unavailable;
    keeper.update(&rb, false).unwrap();
    assert!(events.borrow().contains(&Event::OriginalBpm(0, 120.0)));
    assert!(events.borrow().contains(&Event::MasterOriginalBpm(120.0)));

    // A late path can start a new load without replacing the current track.
    // The committed fallback still belongs to this track and must be replayed
    // to newly inserted routes; if the resolved grid is 120 BPM, it will not
    // result in a second change callback.
    events.borrow_mut().clear();
    keeper.track_trackers[0].analysis_state = AnalysisState::Loading;
    keeper.replay_state_to_module("test", &mut RecordingOutput(events.clone()));
    assert!(events.borrow().contains(&Event::OriginalBpm(0, 120.0)));
    assert!(events.borrow().contains(&Event::MasterOriginalBpm(120.0)));
}

#[test]
fn same_title_path_replacement_resets_deck_and_master_timing_without_metadata() {
    let (mut keeper, events) = keeper_fixture();
    let mut rb = FakeRekordbox::empty();
    rb.load(0, "same title");
    keeper.update(&rb, true).unwrap();
    keeper.anlz_paths[0].value = "/old-analysis/ANLZ0000.DAT".into();
    keeper.track_trackers[0].last_path = keeper.anlz_paths[0].value.clone();
    keeper.track_trackers[0].analysis = Some(cached_analysis());
    keeper.track_trackers[0].analysis_state = AnalysisState::Partial;
    keeper.update(&rb, false).unwrap();
    assert_eq!(keeper.master_td_tracker.original_bpm_changed.value, 190.0);
    assert_eq!(keeper.master_td_tracker.pos_changed.value, 44100);
    let generation = keeper.deck_snapshots()[0].generation;

    events.borrow_mut().clear();
    rb.paths[0] = "/replacement-analysis/ANLZ0000.DAT".into();
    rb.samples[0] = 0;
    keeper.update(&rb, true).unwrap();
    assert_ne!(keeper.deck_snapshots()[0].generation, generation);
    assert!(keeper.track_trackers[0]
        .analysis
        .as_ref()
        .is_none_or(|a| a.grid.is_empty()));
    assert_eq!(keeper.master_td_tracker.pos_changed.value, 0);
    assert_ne!(keeper.master_td_tracker.original_bpm_changed.value, 190.0);
    assert!(events.borrow().contains(&Event::Time(0, 0.0)));
    assert!(events.borrow().contains(&Event::MasterTime(0.0)));
    assert!(events
        .borrow()
        .contains(&Event::MasterPhrase(String::new())));
    assert!(!events
        .borrow()
        .iter()
        .any(|e| matches!(e, Event::Track(_, _) | Event::MasterTrack(_))));

    events.borrow_mut().clear();
    keeper.replay_state_to_module("test", &mut RecordingOutput(events.clone()));
    assert!(!events.borrow().iter().any(|e| matches!(
        e,
        Event::OriginalBpm(_, 0.0 | 190.0) | Event::MasterOriginalBpm(0.0 | 190.0)
    )));
}

/// Run with cargo test --release --locked synthetic_two_deck_timing -- --ignored --nocapture.
/// This exercises the normal BeatKeeper loop and OSC encoder/socket with both
/// steady data and real asynchronous fixture analysis loads.
#[test]
#[ignore]
fn synthetic_two_deck_timing() {
    use crate::outputmodules::osc::Osc;
    use std::net::UdpSocket;

    fn percentile(samples: &mut [f64], quantile: f64) -> f64 {
        samples.sort_by(f64::total_cmp);
        samples[((samples.len() - 1) as f64 * quantile).round() as usize]
    }
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver.set_nonblocking(true).unwrap();
    let logger = ScopedLogger::new(&Arc::new(Logger::new(false)), "timing benchmark");
    let mut keeper = BeatKeeper::new(
        &Config::from_map(Default::default(), logger.clone()),
        logger.clone(),
    )
    .unwrap();
    let mut conf = Config::from_map(Default::default(), logger.clone());
    conf.set("source", "127.0.0.1:0");
    conf.set("destination", receiver.local_addr().unwrap().to_string());
    conf.set("send_every_nth", "1");
    conf.set("msg.master/time", "true");
    conf.set("msg.n/time", "true");
    conf.set("msg.master/beat/subdiv", "4,1,0.5");
    keeper.insert_module("osc".into(), Osc::create(conf, logger).unwrap(), false);

    let fixtures = crate::analysis::tests::fixtures();
    let mut rb = FakeRekordbox::empty();
    rb.load(0, "first");
    rb.load(1, "second");
    let period = Duration::from_secs_f64(1.0 / 120.0);
    for (phase, with_analysis) in [("no analysis", false), ("analysis loads", true)] {
        let start = Instant::now();
        let mut tick_times = Vec::with_capacity(360);
        let mut gaps = Vec::new();
        let mut last_send = None;
        let mut missed = 0;
        for index in 0..360 {
            let tick_start = Instant::now();
            if with_analysis && index % 120 == 0 {
                rb.paths = [
                    fixtures[(index / 120) % 2].to_string_lossy().into(),
                    fixtures[(index / 120 + 1) % 2].to_string_lossy().into(),
                ]
                .into();
            }
            rb.samples = [44100 + (index * 367) as i64, 88200 + (index * 367) as i64];
            keeper.update(&rb, index % 30 == 0).unwrap();
            std::hint::black_box(keeper.deck_snapshots());
            tick_times.push(tick_start.elapsed().as_secs_f64() * 1000.0);
            while let Ok(size) = receiver.recv(&mut [0; 2048]) {
                if size > 0 {
                    // At most one gap sample per tick; several OSC packets may
                    // arrive together from the same transport snapshot.
                    let now = Instant::now();
                    if last_send.is_none_or(|last: Instant| {
                        now.duration_since(last) > Duration::from_millis(1)
                    }) {
                        if let Some(last) = last_send {
                            gaps.push(now.duration_since(last).as_secs_f64() * 1000.0);
                        }
                        last_send = Some(now);
                    }
                }
            }
            if tick_start.elapsed() > period {
                missed += 1;
            }
            thread::sleep(period.saturating_sub(tick_start.elapsed()));
        }
        assert!(!gaps.is_empty());
        println!("{phase}: {:.1} Hz, tick p50/p95/p99 {:.3}/{:.3}/{:.3} ms, send gap p95 {:.3} ms, {missed} missed intervals",
            360.0 / start.elapsed().as_secs_f64(),
            percentile(&mut tick_times, 0.50), percentile(&mut tick_times, 0.95), percentile(&mut tick_times, 0.99),
            percentile(&mut gaps, 0.95));
        if with_analysis {
            assert!(keeper.deck_snapshots().iter().all(|deck| deck
                .analysis
                .as_ref()
                .is_some_and(|analysis| !analysis.rgb.detail.is_empty())));
        }
    }
}

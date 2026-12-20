use super::*;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

struct TempDirectory(PathBuf);

impl TempDirectory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "phasepatch-engine-regression-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, AtomicOrdering::Relaxed),
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn config_path(&self) -> PathBuf {
        self.0.join("config")
    }
}

impl Drop for TempDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Probe(u64);

impl OutputModule for Probe {
    fn status_summary(&self) -> Option<String> {
        Some(self.0.to_string())
    }
}

fn create_probe(_: Config, _: ScopedLogger) -> crate::outputmodules::ModuleCreateOutput {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    Ok(Box::new(Probe(NEXT.fetch_add(1, AtomicOrdering::Relaxed))))
}

fn worker(config_path: PathBuf, entries: HashMap<String, String>) -> EngineWorker {
    let logger = Arc::new(Logger::new(false));
    let config = Config::from_map(entries, ScopedLogger::new(&logger, "Test"));
    let mut modules = gui_module_definitions();
    modules.push(ModuleDefinition::new("probe", "Probe", create_probe));
    let worker = EngineWorker::new(
        config,
        logger,
        modules,
        Arc::new(RwLock::new(TelemetrySnapshot::default())),
        Arc::new(Mutex::new(UpdateState::default())),
        config_path,
    );
    assert!(worker.keeper.is_some());
    worker
}

fn free_address() -> String {
    UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .to_string()
}

fn route_summary(worker: &EngineWorker, id: &str) -> String {
    worker
        .keeper
        .as_ref()
        .unwrap()
        .module_status_summary(id)
        .unwrap()
}

fn assert_osc_and_probe_are_unchanged(worker: &EngineWorker, osc: &str, probe: &str) {
    assert_eq!(route_summary(worker, "osc"), osc);
    assert_eq!(route_summary(worker, "probe"), probe);
}

#[test]
fn failed_udp_bind_restores_existing_route_and_leaves_other_routes_running() {
    let temp = TempDirectory::new();
    let source = free_address();
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    let destination = receiver.local_addr().unwrap().to_string();
    let occupied = UdpSocket::bind("127.0.0.1:0").unwrap();
    let collision = occupied.local_addr().unwrap().to_string();
    let path = temp.config_path();
    let initial_disk = format!("osc.enabled true\nosc.source {source}\nosc.destination {destination}\nprobe.enabled true\n");
    fs::write(&path, &initial_disk).unwrap();
    let mut worker = worker(
        path.clone(),
        HashMap::from([
            ("osc.enabled".into(), "true".into()),
            ("osc.source".into(), source.clone()),
            ("osc.destination".into(), destination),
            ("probe.enabled".into(), "true".into()),
        ]),
    );
    let old_route = route_summary(&worker, "osc");
    let probe = route_summary(&worker, "probe");
    worker.apply_config(HashMap::from([("osc.source".into(), collision)]));
    let result = worker.config_result.as_ref().unwrap();
    assert_eq!(result.revision, 1);
    assert!(result
        .error
        .as_deref()
        .unwrap()
        .contains("Failed to initialize OSC"));
    assert_eq!(result.committed.get("osc.source"), Some(&source));
    assert_osc_and_probe_are_unchanged(&worker, &old_route, &probe);
    assert_eq!(fs::read_to_string(path).unwrap(), initial_disk);
    assert!(
        UdpSocket::bind(source).is_err(),
        "restored route must own the original socket"
    );
}

#[test]
fn failed_save_rolls_back_a_same_socket_replacement() {
    let temp = TempDirectory::new();
    let source = free_address();
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    let receiver_new = UdpSocket::bind("127.0.0.1:0").unwrap();
    let destination = receiver.local_addr().unwrap().to_string();
    let path = temp.config_path();
    // A directory cannot be replaced with a regular configuration file.
    fs::create_dir(&path).unwrap();
    let mut worker = worker(
        path.clone(),
        HashMap::from([
            ("osc.enabled".into(), "true".into()),
            ("osc.source".into(), source.clone()),
            ("osc.destination".into(), destination.clone()),
            ("probe.enabled".into(), "true".into()),
        ]),
    );
    let old_route = route_summary(&worker, "osc");
    let probe = route_summary(&worker, "probe");
    worker.apply_config(HashMap::from([(
        "osc.destination".into(),
        receiver_new.local_addr().unwrap().to_string(),
    )]));
    let result = worker.config_result.as_ref().unwrap();
    assert!(result
        .error
        .as_deref()
        .unwrap()
        .contains("Failed to save config"));
    assert_eq!(result.committed.get("osc.destination"), Some(&destination));
    assert_osc_and_probe_are_unchanged(&worker, &old_route, &probe);
    assert!(path.is_dir());
    assert!(UdpSocket::bind(source).is_err());
}

#[test]
fn live_toggle_persists_only_the_changed_key_preserving_external_edits() {
    let temp = TempDirectory::new();
    let path = temp.config_path();
    fs::write(&path, "# operator changed this externally\nkeeper.decks 3\nprobe.enabled false\nthirdparty.flag keep\n").unwrap();
    let mut worker = worker(
        path.clone(),
        HashMap::from([
            ("keeper.decks".into(), "1".into()),
            ("keeper.rekordbox_version".into(), "".into()),
            ("probe.enabled".into(), "false".into()),
        ]),
    );
    worker.toggle_module("probe", true);
    let result = worker.config_result.as_ref().unwrap();
    assert!(result.error.is_none());
    assert_eq!(
        result.committed.get("keeper.decks").map(String::as_str),
        Some("1")
    );
    assert_eq!(
        result.committed.get("probe.enabled").map(String::as_str),
        Some("true")
    );
    assert!(worker.keeper.as_ref().unwrap().has_module("probe"));
    assert_eq!(fs::read_to_string(path).unwrap(), "# operator changed this externally\nkeeper.decks 3\nprobe.enabled true\nthirdparty.flag keep\n");
}

#[test]
fn invalid_timing_edit_does_not_change_runtime_or_disk() {
    let temp = TempDirectory::new();
    let path = temp.config_path();
    let original = "keeper.update_rate 120\nprobe.enabled true\n";
    fs::write(&path, original).unwrap();
    let mut worker = worker(
        path.clone(),
        HashMap::from([
            ("keeper.update_rate".into(), "120".into()),
            ("probe.enabled".into(), "true".into()),
        ]),
    );
    let probe = route_summary(&worker, "probe");
    worker.apply_config(HashMap::from([("keeper.update_rate".into(), "0".into())]));
    let result = worker.config_result.as_ref().unwrap();
    assert!(result
        .error
        .as_deref()
        .unwrap()
        .contains("keeper.update_rate"));
    assert_eq!(worker.update_rate, 120);
    assert_eq!(route_summary(&worker, "probe"), probe);
    assert_eq!(fs::read_to_string(path).unwrap(), original);
}

fn loaded_deck(index: usize, generation: u64) -> DeckSnapshot {
    DeckSnapshot {
        index,
        loaded: true,
        generation,
        track: TrackInfo {
            title: "Same title".into(),
            artist: "Artist".into(),
            album: "Album".into(),
        },
        ..DeckSnapshot::default()
    }
}

#[test]
fn history_uses_generation_and_epoch_and_labels_real_master_transitions() {
    let mut history = SessionHistory::default();
    let mut deck = loaded_deck(0, 1);
    history.observe(true, 1, Some(&deck));
    history.observe(true, 1, Some(&deck));
    deck.track.artist = "Metadata correction".into();
    history.observe(true, 1, Some(&deck));
    assert_eq!(history.entries.len(), 1);
    let earlier_snapshot = history.entries.clone();
    deck.generation += 1;
    history.observe(true, 1, Some(&deck));
    assert_eq!(earlier_snapshot.len(), 1);
    let next = loaded_deck(1, 1);
    history.observe(true, 1, Some(&next));
    history.observe(true, 1, None);
    history.observe(true, 1, Some(&next));
    history.observe(false, 1, Some(&next));
    history.observe(true, 2, Some(&next));
    history.observe(true, 2, Some(&next));
    let kinds: Vec<_> = history.entries.iter().map(|entry| entry.kind).collect();
    assert_eq!(
        kinds,
        [
            HistoryKind::Attached,
            HistoryKind::TrackChanged,
            HistoryKind::Handover,
            HistoryKind::MasterRestored,
            HistoryKind::Reattached
        ]
    );
    assert_eq!(history.entries[2].deck, 1);
    assert_eq!(history.entries[1].track.artist, "Metadata correction");
    assert!(history
        .entries
        .windows(2)
        .all(|rows| rows[0].timestamp <= rows[1].timestamp));
}

#[test]
fn history_has_a_bounded_session_capacity() {
    let mut history = SessionHistory::default();
    for generation in 0..HISTORY_LIMIT + 3 {
        let mut deck = loaded_deck(0, generation as u64);
        deck.track.title = format!("Track {generation}");
        history.observe(true, 1, Some(&deck));
    }
    assert_eq!(history.entries.len(), HISTORY_LIMIT);
    assert_eq!(history.entries.first().unwrap().track.title, "Track 3");
    assert_eq!(
        history.entries.last().unwrap().track.title,
        format!("Track {}", HISTORY_LIMIT + 2)
    );
}

#[test]
fn tick_metrics_counts_cumulative_target_intervals() {
    let mut metrics = TickMetrics::default();
    let start = Instant::now() - Duration::from_secs(2);
    let target = Duration::from_millis(8);
    for interval in 0..=100 {
        metrics.record(start + Duration::from_millis(interval * 10), target);
    }
    assert_eq!(metrics.observed_hz, 100.0);
    assert_eq!(metrics.missed_intervals, 25);
    assert!(metrics.p99_ms >= metrics.p95_ms && metrics.p95_ms >= metrics.p50_ms);
    metrics.reset_rate();
    assert_eq!(metrics.observed_hz, 0.0);
    assert_eq!(metrics.missed_intervals, 25);
}

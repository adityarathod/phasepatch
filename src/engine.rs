use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, VecDeque};
#[cfg(test)]
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
#[cfg(test)]
use std::time::UNIX_EPOCH;
use std::time::{Duration, Instant, SystemTime};

use crate::beatkeeper::{BeatKeeper, Rekordbox, TrackInfo};
use crate::config::Config;
use crate::log::{Logger, ScopedLogger};
use crate::memory::{MemoryReadError, MemoryReadErrorType};
use crate::offsets::RekordboxOffsets;
use crate::outputmodules::{gui_module_definitions, ModuleDefinition, ModuleHealth, OutputModule};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const RELEASE_URL: &str = "https://github.com/adityarathod/phasepatch/releases/latest";

const RECONNECT_BACKOFF: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Default)]
pub enum ConnectionState {
    #[default]
    Stopped,
    Searching,
    Connected {
        version: String,
    },
    Error {
        message: String,
        hint: Option<String>,
    },
}

#[derive(Debug, Clone, Default)]
pub struct DeckSnapshot {
    pub index: usize,
    pub is_master: bool,
    pub loaded: bool,
    pub track: TrackInfo,
    pub bpm: f32,
    pub original_bpm: f32,
    pub beat: f32,
    pub time_secs: f32,
    pub phrase: String,
    pub next_phrase: String,
    pub next_phrase_in: i32,
    pub has_beatgrid: bool,
    pub has_song_structure: bool,
    pub available: bool,
    pub generation: u64,
    pub connection_epoch: u64,
    pub sample_at: Option<Instant>,
    pub raw_position: Option<f64>,
    pub output_position: Option<f64>,
    pub measured_bpm: Option<f32>,
    pub playback_rate: Option<f64>,
    pub moving: bool,
    pub discontinuity: u64,
    pub analysis: Option<Arc<crate::analysis::TrackAnalysis>>,
    pub analysis_state: crate::analysis::AnalysisState,
}

#[derive(Debug, Clone)]
pub struct ModuleStatus {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub active: bool,
    pub summary: String,
    pub error: Option<String>,
    pub health: ModuleHealth,
}

#[derive(Debug, Clone)]
pub struct UpdateCheckResult {
    pub exe_up_to_date: bool,
    pub latest_exe_version: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct ConfigResult {
    pub revision: u64,
    pub error: Option<String>,
    pub committed: HashMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryKind {
    Attached,
    Reattached,
    Handover,
    TrackChanged,
    MasterRestored,
}

impl HistoryKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Attached => "Attached",
            Self::Reattached => "Reattached",
            Self::Handover => "Master handover",
            Self::TrackChanged => "Track change",
            Self::MasterRestored => "Master restored",
        }
    }
}

#[derive(Debug, Clone)]
pub struct HistoryEntry {
    pub timestamp: SystemTime,
    pub deck: usize,
    pub track: TrackInfo,
    pub kind: HistoryKind,
}

#[derive(Debug, Clone, Default)]
pub struct TelemetrySnapshot {
    pub running: bool,
    pub connection: ConnectionState,
    pub decks_configured: usize,
    pub master_deck: Option<usize>,
    pub decks: Vec<DeckSnapshot>,
    pub modules: Vec<ModuleStatus>,
    pub available_versions: Vec<String>,
    pub selected_version: String,
    pub update_status: Option<UpdateCheckResult>,
    pub checking_updates: bool,
    pub tick_count: u64,
    pub decks_available: usize,
    pub source_build: Option<String>,
    pub connection_epoch: u64,
    pub configured_hz: u64,
    pub observed_hz: f64,
    pub output_offset_ms: f64,
    pub missed_intervals: u64,
    pub tick_p50_ms: f64,
    pub tick_p95_ms: f64,
    pub tick_p99_ms: f64,
    pub sample_valid: bool,
    pub history: Arc<Vec<HistoryEntry>>,
    pub setlist_path: Option<String>,
    pub config_result: Option<Arc<ConfigResult>>,
}

pub enum EngineCommand {
    Start,
    Stop,
    Reconnect,
    ApplyConfig(HashMap<String, String>),
    ToggleModule { id: String, enabled: bool },
    CheckUpdates,
    Shutdown,
}

pub struct EngineHandle {
    cmd_tx: mpsc::Sender<EngineCommand>,
    snapshot: Arc<RwLock<TelemetrySnapshot>>,
    logger: Arc<Logger>,
    join_handle: Mutex<Option<thread::JoinHandle<()>>>,
}

impl EngineHandle {
    pub fn spawn(initial_config: Config, logger: Arc<Logger>) -> Self {
        Self::spawn_at(initial_config, logger, PathBuf::from("config"))
    }

    fn spawn_at(initial_config: Config, logger: Arc<Logger>, config_path: PathBuf) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let decks_configured = initial_config
            .get_or_default_silent("keeper.decks", 2usize)
            .clamp(1, 4);
        let initial_decks = (0..decks_configured)
            .map(|index| DeckSnapshot {
                index,
                ..DeckSnapshot::default()
            })
            .collect();

        let module_defs = gui_module_definitions();
        let initial_modules = module_defs
            .iter()
            .map(|def| ModuleStatus {
                id: def.config_name.clone(),
                name: def.pretty_name.clone(),
                enabled: initial_config
                    .get_or_default_silent(&format!("{}.enabled", def.config_name), false),
                active: false,
                summary: String::new(),
                error: None,
                health: ModuleHealth::default(),
            })
            .collect();

        let initial_snapshot = TelemetrySnapshot {
            running: true,
            connection: ConnectionState::Searching,
            decks_configured,
            master_deck: None,
            decks: initial_decks,
            modules: initial_modules,
            available_versions: Vec::new(),
            selected_version: initial_config
                .get_raw("keeper.rekordbox_version")
                .unwrap_or("")
                .trim()
                .to_string(),
            update_status: None,
            checking_updates: false,
            tick_count: 0,
            decks_available: 0,
            source_build: None,
            connection_epoch: 0,
            configured_hz: initial_config.get_or_default_silent("keeper.update_rate", 50),
            observed_hz: 0.0,
            output_offset_ms: initial_config
                .get_or_default_silent("keeper.delay_compensation", 0.0),
            missed_intervals: 0,
            tick_p50_ms: 0.0,
            tick_p95_ms: 0.0,
            tick_p99_ms: 0.0,
            sample_valid: false,
            history: Arc::new(Vec::new()),
            setlist_path: None,
            config_result: None,
        };

        let snapshot = Arc::new(RwLock::new(initial_snapshot));
        let update_state = Arc::new(Mutex::new(UpdateState::default()));

        let worker_snapshot = snapshot.clone();
        let worker_logger = logger.clone();
        let worker_update_state = update_state.clone();

        let handle = thread::Builder::new()
            .name("rkbx-engine".to_string())
            .spawn(move || {
                let mut worker = EngineWorker::new(
                    initial_config,
                    worker_logger,
                    module_defs,
                    worker_snapshot,
                    worker_update_state,
                    config_path,
                );
                worker.run(cmd_rx);
            })
            .expect("failed to spawn engine worker thread");

        EngineHandle {
            cmd_tx,
            snapshot,
            logger,
            join_handle: Mutex::new(Some(handle)),
        }
    }

    pub fn send(&self, cmd: EngineCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn snapshot(&self) -> TelemetrySnapshot {
        self.snapshot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn logger(&self) -> &Arc<Logger> {
        &self.logger
    }

    pub fn shutdown(&self) {
        let _ = self.cmd_tx.send(EngineCommand::Shutdown);
        let handle = self
            .join_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(handle) = handle {
            let deadline = Instant::now() + Duration::from_millis(500);
            while !handle.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Default)]
struct UpdateState {
    checking: bool,
    status: Option<UpdateCheckResult>,
}

const HISTORY_LIMIT: usize = 2000;

#[derive(Default)]
struct SessionHistory {
    entries: Arc<Vec<HistoryEntry>>,
    last: Option<(u64, usize, u64)>,
    last_epoch: Option<u64>,
}

impl SessionHistory {
    fn observe(&mut self, attached: bool, epoch: u64, master: Option<&DeckSnapshot>) {
        if !attached {
            self.last = None;
            self.last_epoch = None;
            return;
        }
        let Some(deck) = master.filter(|deck| deck.loaded) else {
            self.last = None;
            return;
        };
        let next = (epoch, deck.index, deck.generation);
        if self.last == Some(next) {
            return;
        }
        let kind = if self.last_epoch != Some(epoch) {
            if self.entries.is_empty() {
                HistoryKind::Attached
            } else {
                HistoryKind::Reattached
            }
        } else if let Some((_, previous, _)) = self.last {
            if previous != deck.index {
                HistoryKind::Handover
            } else {
                HistoryKind::TrackChanged
            }
        } else {
            HistoryKind::MasterRestored
        };
        let entries = Arc::make_mut(&mut self.entries);
        if entries.len() == HISTORY_LIMIT {
            entries.remove(0);
        }
        entries.push(HistoryEntry {
            timestamp: SystemTime::now(),
            deck: deck.index,
            track: deck.track.clone(),
            kind,
        });
        self.last = Some(next);
        self.last_epoch = Some(epoch);
    }
}

#[derive(Default)]
struct TickMetrics {
    period: Option<Duration>,
    window_start: Option<Instant>,
    tick_count: u64,
    durations_ms: VecDeque<f64>,
    observed_hz: f64,
    p50_ms: f64,
    p95_ms: f64,
    p99_ms: f64,
    missed_intervals: u64,
}

impl TickMetrics {
    fn record(&mut self, start: Instant, period: Duration) {
        if self.period != Some(period) {
            self.reset_rate();
            self.period = Some(period);
        }
        let window = *self.window_start.get_or_insert(start);
        self.tick_count += 1;
        if self.durations_ms.len() == 512 {
            self.durations_ms.pop_front();
        }
        self.durations_ms
            .push_back(start.elapsed().as_secs_f64() * 1000.0);
        let elapsed = start.duration_since(window).as_secs_f64();
        if elapsed >= 1.0 {
            let intervals = self.tick_count.saturating_sub(1);
            self.observed_hz = intervals as f64 / elapsed;
            let expected = (start.duration_since(window).as_nanos() / period.as_nanos()) as u64;
            self.missed_intervals = self
                .missed_intervals
                .saturating_add(expected.saturating_sub(intervals));
            let mut sorted: Vec<_> = self.durations_ms.iter().copied().collect();
            sorted.sort_by(f64::total_cmp);
            let percentile =
                |p: f64| sorted[((sorted.len() as f64 * p).ceil() as usize).saturating_sub(1)];
            self.p50_ms = percentile(0.50);
            self.p95_ms = percentile(0.95);
            self.p99_ms = percentile(0.99);
            self.window_start = Some(start);
            self.tick_count = 1;
        }
    }

    fn reset_rate(&mut self) {
        self.period = None;
        self.window_start = None;
        self.tick_count = 0;
        self.observed_hz = 0.0;
        self.p50_ms = 0.0;
        self.p95_ms = 0.0;
        self.p99_ms = 0.0;
        self.durations_ms.clear();
    }
}

struct EngineWorker {
    config: Config,
    config_path: PathBuf,
    config_result: Option<Arc<ConfigResult>>,
    config_revision: u64,
    tick_metrics: TickMetrics,
    history: SessionHistory,
    logger: Arc<Logger>,
    engine_logger: ScopedLogger,
    keeper_logger: ScopedLogger,
    module_defs: Vec<ModuleDefinition>,
    module_errors: HashMap<String, String>,
    offsets_map: HashMap<String, RekordboxOffsets>,
    available_versions: Vec<String>,
    selected_version: String,
    offsets_error: Option<(String, Option<String>)>,
    keeper: Option<BeatKeeper>,
    keeper_init_error: Option<String>,
    rekordbox: Option<Rekordbox>,
    running: bool,
    connection: ConnectionState,
    update_rate: u64,
    slow_update_every_nth: u64,
    tick_counter: u64,
    total_ticks: u64,
    next_reconnect_at: Option<Instant>,
    snapshot: Arc<RwLock<TelemetrySnapshot>>,
    update_state: Arc<Mutex<UpdateState>>,
}

impl EngineWorker {
    fn new(
        initial_config: Config,
        logger: Arc<Logger>,
        module_defs: Vec<ModuleDefinition>,
        snapshot: Arc<RwLock<TelemetrySnapshot>>,
        update_state: Arc<Mutex<UpdateState>>,
        config_path: PathBuf,
    ) -> Self {
        let engine_logger = ScopedLogger::new(&logger, "Engine");
        let keeper_logger = ScopedLogger::new(&logger, "BeatKeeper");

        let debug_enabled = initial_config.get_or_default_silent("app.debug", false);
        logger.set_debug_enabled(debug_enabled);

        let keeper_conf = initial_config.reduce_to_namespace("keeper");
        let update_rate = keeper_conf
            .get_or_default_silent("update_rate", 50u64)
            .clamp(1, 1000);
        let slow_update_every_nth = keeper_conf
            .get_or_default_silent("slow_update_every_nth", 50u64)
            .clamp(1, 10_000);

        let (keeper, keeper_init_error) =
            match BeatKeeper::new(&initial_config, keeper_logger.clone()) {
                Ok(k) => (Some(k), None),
                Err(e) => {
                    engine_logger.err(&e);
                    (None, Some(e))
                }
            };

        let mut worker = EngineWorker {
            config: initial_config,
            config_path,
            config_result: None,
            config_revision: 0,
            tick_metrics: TickMetrics::default(),
            history: SessionHistory::default(),
            logger,
            engine_logger,
            keeper_logger,
            module_defs,
            module_errors: HashMap::new(),
            offsets_map: HashMap::new(),
            available_versions: Vec::new(),
            selected_version: String::new(),
            offsets_error: None,
            keeper,
            keeper_init_error,
            rekordbox: None,
            running: true,
            connection: ConnectionState::Searching,
            update_rate,
            slow_update_every_nth,
            tick_counter: 0,
            total_ticks: 0,
            next_reconnect_at: None,
            snapshot,
            update_state,
        };

        worker.load_offsets();
        worker.init_modules_from_config();

        if worker
            .config
            .get_or_default_silent("app.auto_update", false)
        {
            worker.spawn_update_check();
        }

        if worker.keeper_init_error.is_some() {
            worker.connection = ConnectionState::Error {
                message: worker.keeper_init_error.clone().unwrap_or_default(),
                hint: None,
            };
        } else if let Some((ref message, ref hint)) = worker.offsets_error {
            worker.connection = ConnectionState::Error {
                message: message.clone(),
                hint: hint.clone(),
            };
        } else {
            worker.keeper_logger.info("Looking for Rekordbox...");
            worker.connection = ConnectionState::Searching;
        }

        worker.publish_snapshot();
        worker
    }

    fn run(&mut self, cmd_rx: mpsc::Receiver<EngineCommand>) {
        loop {
            // Drain any pending commands first for immediate responsiveness
            loop {
                match cmd_rx.try_recv() {
                    Ok(cmd) => {
                        if !self.handle_command(cmd) {
                            self.shutdown_cleanup();
                            return;
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.shutdown_cleanup();
                        return;
                    }
                }
            }

            if !self.running {
                self.publish_snapshot();
                match cmd_rx.recv() {
                    Ok(cmd) => {
                        if !self.handle_command(cmd) {
                            self.shutdown_cleanup();
                            return;
                        }
                    }
                    Err(_) => {
                        self.shutdown_cleanup();
                        return;
                    }
                }
                continue;
            }

            if let Some(err) = self.keeper_init_error.clone() {
                self.connection = ConnectionState::Error {
                    message: err,
                    hint: None,
                };
                self.publish_snapshot();
                match cmd_rx.recv() {
                    Ok(cmd) => {
                        if !self.handle_command(cmd) {
                            self.shutdown_cleanup();
                            return;
                        }
                    }
                    Err(_) => {
                        self.shutdown_cleanup();
                        return;
                    }
                }
                continue;
            }

            if let Some((message, hint)) = self.offsets_error.clone() {
                self.connection = ConnectionState::Error { message, hint };
                self.publish_snapshot();
                match cmd_rx.recv() {
                    Ok(cmd) => {
                        if !self.handle_command(cmd) {
                            self.shutdown_cleanup();
                            return;
                        }
                    }
                    Err(_) => {
                        self.shutdown_cleanup();
                        return;
                    }
                }
                continue;
            }

            if self.rekordbox.is_some() {
                let tick_start = Instant::now();
                let slow = (self.tick_counter % self.slow_update_every_nth.max(1)) == 0;

                let step_result = {
                    let rb = self.rekordbox.as_ref().unwrap();
                    let keeper = self.keeper.as_mut().unwrap();
                    keeper.step(rb, slow)
                };

                match step_result {
                    Ok(()) => {
                        self.tick_counter = self.tick_counter.wrapping_add(1);
                        self.total_ticks = self.total_ticks.wrapping_add(1);
                        self.connection = ConnectionState::Connected {
                            version: self.selected_version.clone(),
                        };
                        let period = Duration::from_micros(1_000_000 / self.update_rate.max(1));
                        self.publish_snapshot();
                        self.tick_metrics.record(tick_start, period);

                        let deadline = tick_start + period;
                        while self.running && self.rekordbox.is_some() {
                            let remaining = deadline.saturating_duration_since(Instant::now());
                            if remaining.is_zero() {
                                break;
                            }
                            if !self.wait_for_command(&cmd_rx, remaining) {
                                self.shutdown_cleanup();
                                return;
                            }
                        }
                    }
                    Err(e) => {
                        if let Some(keeper) = self.keeper.as_mut() {
                            keeper.report_error(e.clone());
                            keeper.reset_playback_state();
                        }
                        self.rekordbox = None;
                        self.keeper_logger.err("Connection to Rekordbox lost");
                        self.keeper_logger.info("Reconnecting in 3s...");
                        self.connection = error_to_connection_state(&e);
                        self.next_reconnect_at = Some(Instant::now() + RECONNECT_BACKOFF);
                        self.publish_snapshot();
                    }
                }
            } else {
                if let Some(deadline) = self.next_reconnect_at {
                    let now = Instant::now();
                    if now < deadline {
                        if !self.wait_for_command(&cmd_rx, deadline - now) {
                            self.shutdown_cleanup();
                            return;
                        }
                        continue;
                    }
                }

                // Attempt connection
                let Some(offset) = self.offsets_map.get(&self.selected_version).cloned() else {
                    self.offsets_error = Some((
                        format!(
                            "Offsets for Rekordbox version '{}' not available",
                            self.selected_version
                        ),
                        Some("Select a built-in Rekordbox version in Setup.".into()),
                    ));
                    continue;
                };

                let decks_count = self.keeper.as_ref().map(|k| k.decks_count()).unwrap_or(2);

                match Rekordbox::new(offset, decks_count) {
                    Ok(rb) => {
                        self.rekordbox = Some(rb);
                        if let Some(keeper) = self.keeper.as_mut() {
                            keeper.clear_last_error();
                        }
                        self.next_reconnect_at = None;
                        self.tick_counter = 0;
                        self.connection = ConnectionState::Connected {
                            version: self.selected_version.clone(),
                        };
                        let build = self
                            .rekordbox
                            .as_ref()
                            .and_then(|rb| rb.source_build())
                            .unwrap_or("unknown build");
                        self.keeper_logger.good(&format!(
                            "Connected to Rekordbox {build} (profile {})",
                            self.selected_version
                        ));
                        if self.selected_version == "7.2.20" && build != "7.2.20.0354" {
                            self.keeper_logger.warn(
                                "This profile was validated on macOS arm64 build 7.2.20.0354 only",
                            );
                        }
                        if decks_count > 2 {
                            self.keeper_logger.warn(
                                "MacOS decks 3/4 have inferred offsets and require live validation",
                            );
                        }
                        self.publish_snapshot();
                    }
                    Err(e) => {
                        if let Some(keeper) = self.keeper.as_mut() {
                            keeper.report_error(e.clone());
                        }
                        self.connection = error_to_connection_state(&e);
                        self.next_reconnect_at = Some(Instant::now() + RECONNECT_BACKOFF);
                        self.publish_snapshot();
                    }
                }
            }
        }
    }

    /// Waits up to `timeout` for a command. Returns `false` if the worker should shut down.
    fn wait_for_command(
        &mut self,
        cmd_rx: &mpsc::Receiver<EngineCommand>,
        timeout: Duration,
    ) -> bool {
        match cmd_rx.recv_timeout(timeout) {
            Ok(cmd) => self.handle_command(cmd),
            Err(RecvTimeoutError::Timeout) => true,
            Err(RecvTimeoutError::Disconnected) => false,
        }
    }

    /// Handles a single command. Returns `false` when the worker should shut down.
    fn handle_command(&mut self, cmd: EngineCommand) -> bool {
        match cmd {
            EngineCommand::Start => {
                if !self.running {
                    self.running = true;
                    self.next_reconnect_at = None;
                    if let Some(keeper) = self.keeper.as_mut() {
                        keeper.clear_last_error();
                    }
                    if self.offsets_error.is_none() && self.keeper_init_error.is_none() {
                        self.connection = ConnectionState::Searching;
                        self.engine_logger.info("Engine started");
                    }
                    self.publish_snapshot();
                }
                true
            }
            EngineCommand::Stop => {
                self.running = false;
                self.rekordbox = None;
                self.next_reconnect_at = None;
                if let Some(keeper) = self.keeper.as_mut() {
                    keeper.reset_playback_state();
                    keeper.clear_last_error();
                }
                self.connection = ConnectionState::Stopped;
                self.engine_logger.info("Engine stopped");
                self.publish_snapshot();
                true
            }
            EngineCommand::Reconnect => {
                self.rekordbox = None;
                self.next_reconnect_at = None;
                self.running = true;
                if let Some(keeper) = self.keeper.as_mut() {
                    keeper.reset_playback_state();
                    keeper.clear_last_error();
                }
                if self.offsets_error.is_none() && self.keeper_init_error.is_none() {
                    self.connection = ConnectionState::Searching;
                    self.engine_logger.info("Reconnecting to Rekordbox...");
                }
                self.publish_snapshot();
                true
            }
            EngineCommand::ApplyConfig(new_entries) => {
                self.apply_config(new_entries);
                self.publish_snapshot();
                true
            }
            EngineCommand::ToggleModule { id, enabled } => {
                self.toggle_module(&id, enabled);
                self.publish_snapshot();
                true
            }
            EngineCommand::CheckUpdates => {
                self.spawn_update_check();
                self.publish_snapshot();
                true
            }
            EngineCommand::Shutdown => false,
        }
    }

    fn shutdown_cleanup(&mut self) {
        self.running = false;
        self.rekordbox = None;
        if let Some(keeper) = self.keeper.as_mut() {
            keeper.reset_playback_state();
            keeper.remove_all_modules();
        }
        self.connection = ConnectionState::Stopped;
        self.publish_snapshot();
    }

    fn load_offsets(&mut self) {
        match RekordboxOffsets::built_in(ScopedLogger::new(&self.logger, "Parser")) {
            Ok(map) => {
                if map.is_empty() {
                    let msg = "Built-in offsets contain no Rekordbox versions".to_string();
                    self.engine_logger.err(&msg);
                    self.offsets_map.clear();
                    self.available_versions.clear();
                    self.offsets_error = Some((
                        msg,
                        Some(
                            "Install a Phasepatch build with supported Rekordbox profiles.".into(),
                        ),
                    ));
                    self.resolve_selected_version();
                    return;
                }

                let mut versions: Vec<String> = map.keys().cloned().collect();
                versions.sort_by(|a, b| cmp_versions(b, a));
                self.engine_logger
                    .info(&format!("Rekordbox versions available: {versions:?}"));
                self.offsets_map = map;
                self.available_versions = versions;
                self.offsets_error = None;
                self.resolve_selected_version();
            }
            Err(e) => {
                let msg = format!("Failed to parse built-in offsets: {e}");
                self.engine_logger.err(&msg);
                self.offsets_map.clear();
                self.available_versions.clear();
                self.offsets_error = Some((
                    msg,
                    Some("Enable debug logging for built-in profile parser details.".into()),
                ));
                self.resolve_selected_version();
            }
        }
    }

    fn resolve_selected_version(&mut self) {
        let configured = self
            .config
            .get_raw("keeper.rekordbox_version")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let selected = match configured {
            Some(v) => v,
            None => {
                if let Some(latest) = self.available_versions.first() {
                    self.engine_logger
                        .warn("No Rekordbox version specified in config; using latest available");
                    latest.clone()
                } else {
                    String::new()
                }
            }
        };

        self.selected_version = selected;

        if self.offsets_error.is_none() {
            if self.selected_version.is_empty()
                || !self.offsets_map.contains_key(&self.selected_version)
            {
                let msg = format!(
                    "Offsets for Rekordbox version '{}' are not available",
                    self.selected_version
                );
                self.engine_logger.err(&msg);
                self.offsets_error = Some((
                    msg,
                    Some("Select one of the built-in Rekordbox versions in Setup.".into()),
                ));
            } else {
                self.engine_logger.info(&format!(
                    "Targeting Rekordbox version: {}",
                    self.selected_version
                ));
            }
        }
    }

    fn init_modules_from_config(&mut self) {
        let Some(keeper) = self.keeper.as_mut() else {
            return;
        };
        keeper.remove_all_modules();
        self.module_errors.clear();

        self.engine_logger.info("Initializing output modules...");
        for def in &self.module_defs {
            let enabled = self
                .config
                .get_or_default_silent(&format!("{}.enabled", def.config_name), false);
            if !enabled {
                continue;
            }
            let conf = self.config.reduce_to_namespace(&def.config_name);
            let mod_logger = ScopedLogger::new(&self.logger, &def.pretty_name);
            match (def.create)(conf, mod_logger) {
                Ok(instance) => {
                    self.engine_logger
                        .info(&format!("Started module: {}", def.pretty_name));
                    keeper.insert_module(def.config_name.clone(), instance, false);
                }
                Err(err_msg) => {
                    self.engine_logger.err(&format!(
                        "Failed to start module {}: {err_msg}",
                        def.pretty_name
                    ));
                    self.module_errors.insert(def.config_name.clone(), err_msg);
                }
            }
        }
    }

    fn apply_config(&mut self, changes: HashMap<String, String>) {
        let result = self.commit_config(changes, None);
        self.finish_config_request(result);
    }

    fn toggle_module(&mut self, id: &str, enabled: bool) {
        let result = if self.module_defs.iter().any(|def| def.config_name == id) {
            self.commit_config(
                HashMap::from([(format!("{id}.enabled"), enabled.to_string())]),
                Some(id),
            )
        } else {
            Err(format!("Unknown output module '{id}'"))
        };
        self.finish_config_request(result);
    }

    fn finish_config_request(&mut self, result: Result<(), String>) {
        let error = result.err();
        if let Some(message) = &error {
            self.engine_logger.err(message);
        }
        self.config_revision = self.config_revision.wrapping_add(1);
        self.config_result = Some(Arc::new(ConfigResult {
            revision: self.config_revision,
            error,
            committed: self.config.entries().clone(),
        }));
    }

    fn commit_config(
        &mut self,
        changes: HashMap<String, String>,
        retry: Option<&str>,
    ) -> Result<(), String> {
        let old_config = self.config.clone();
        let mut candidate = old_config.clone();
        let mut delta = HashMap::new();
        for (key, value) in changes {
            if old_config.get_raw(&key) != Some(value.as_str()) {
                candidate.set(&key, &value);
                delta.insert(key, value);
            }
        }
        candidate.validate_changes(&old_config)?;
        let old_version = self.selected_version.clone();
        let old_decks = old_config.get_or_default_silent("keeper.decks", 2usize);
        let new_version = candidate
            .get_raw("keeper.rekordbox_version")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&old_version);
        if new_version != old_version && !self.offsets_map.contains_key(new_version) {
            return Err(format!(
                "Offsets for Rekordbox version '{new_version}' are unavailable"
            ));
        }

        // Stage replacements without replaying playback until the file has been saved.
        // A UDP source's unchanged bind address may require closing the prior instance.
        let keeper = self
            .keeper
            .as_mut()
            .ok_or("Tracking engine is unavailable")?;
        let mut staged: Vec<(ModuleDefinition, Option<Box<dyn OutputModule>>)> = Vec::new();
        let mut released = Vec::new();
        let stage_result = (|| -> Result<(), String> {
            for def in &self.module_defs {
                let id = &def.config_name;
                let enabled = candidate.get_or_default_silent(&format!("{id}.enabled"), false);
                let changed = namespace_changed(&old_config, &candidate, id);
                if !changed && retry != Some(id.as_str()) {
                    continue;
                }
                if !enabled {
                    staged.push((def.clone(), None));
                    continue;
                }
                if !changed && keeper.has_module(id) {
                    continue;
                }
                let create = || {
                    (def.create)(
                        candidate.reduce_to_namespace(id),
                        ScopedLogger::new(&self.logger, &def.pretty_name),
                    )
                };
                let instance = match create() {
                    Ok(instance) => instance,
                    Err(_) if keeper.remove_module(id) => {
                        released.push(def.clone());
                        create()
                            .map_err(|e| format!("Failed to initialize {}: {e}", def.pretty_name))?
                    }
                    Err(e) => return Err(format!("Failed to initialize {}: {e}", def.pretty_name)),
                };
                staged.push((def.clone(), Some(instance)));
            }
            if !delta.is_empty() {
                Config::from_map(delta, ScopedLogger::new(&self.logger, "Config"))
                    .save_preserving_comments(&self.config_path)
                    .map_err(|e| format!("Failed to save config: {e}"))?;
            }
            Ok(())
        })();
        if let Err(message) = stage_result {
            drop(staged);
            let mut rollback_errors = Vec::new();
            for def in released {
                match (def.create)(
                    old_config.reduce_to_namespace(&def.config_name),
                    ScopedLogger::new(&self.logger, &def.pretty_name),
                ) {
                    Ok(instance) => keeper.insert_module(def.config_name.clone(), instance, true),
                    Err(e) => {
                        rollback_errors.push(format!("{}: {e}", def.pretty_name));
                        self.module_errors.insert(def.config_name.clone(), e);
                    }
                }
            }
            return if rollback_errors.is_empty() {
                Err(message)
            } else {
                Err(format!(
                    "{message}. Could not restore {}",
                    rollback_errors.join(", ")
                ))
            };
        }

        for (def, instance) in staged {
            let id = &def.config_name;
            self.module_errors.remove(id);
            if let Some(instance) = instance {
                keeper.insert_module(id.clone(), instance, true);
                self.engine_logger
                    .info(&format!("Applied route: {}", def.pretty_name));
            } else {
                keeper.remove_module(id);
                self.engine_logger
                    .info(&format!("Stopped route: {}", def.pretty_name));
            }
        }
        self.config = candidate;
        self.logger
            .set_debug_enabled(self.config.get_or_default_silent("app.debug", false));
        self.update_rate = self
            .config
            .get_or_default_silent("keeper.update_rate", 50u64)
            .clamp(1, 1000);
        self.slow_update_every_nth = self
            .config
            .get_or_default_silent("keeper.slow_update_every_nth", 50u64)
            .clamp(1, 10_000);
        keeper.update_live_config(&self.config);
        if !self.offsets_map.is_empty() {
            self.offsets_error = None;
            self.resolve_selected_version();
        }
        if self.selected_version != old_version
            || self.config.get_or_default_silent("keeper.decks", 2usize) != old_decks
        {
            self.engine_logger
                .info("Rekordbox profile or deck count changed; reconnecting");
            self.rekordbox = None;
            self.next_reconnect_at = None;
            if let Some(keeper) = self.keeper.as_mut() {
                keeper.reset_playback_state();
                keeper.clear_last_error();
            }
            if self.running {
                self.connection = match &self.offsets_error {
                    Some((message, hint)) => ConnectionState::Error {
                        message: message.clone(),
                        hint: hint.clone(),
                    },
                    None => ConnectionState::Searching,
                };
            }
        }
        Ok(())
    }

    fn spawn_update_check(&mut self) {
        {
            let mut state = self.update_state.lock().unwrap_or_else(|e| e.into_inner());
            if state.checking {
                return;
            }
            state.checking = true;
        }

        let logger = ScopedLogger::new(&self.logger, "Update");
        let update_state = self.update_state.clone();
        let snapshot = self.snapshot.clone();

        let spawned = thread::Builder::new()
            .name("rkbx-updater".to_string())
            .spawn(move || {
                let result = run_update_check(&logger);

                {
                    let mut state = update_state.lock().unwrap_or_else(|e| e.into_inner());
                    state.checking = false;
                    state.status = Some(result.clone());
                }
                {
                    let mut snap = snapshot.write().unwrap_or_else(|e| e.into_inner());
                    snap.checking_updates = false;
                    snap.update_status = Some(result);
                }
            });
        if let Err(error) = spawned {
            let mut state = self.update_state.lock().unwrap_or_else(|e| e.into_inner());
            state.checking = false;
            state.status = Some(UpdateCheckResult {
                exe_up_to_date: false,
                latest_exe_version: None,
                message: format!("Could not start update check: {error}"),
            });
        }
    }

    fn publish_snapshot(&mut self) {
        let decks_configured = self
            .config
            .get_or_default_silent("keeper.decks", 2usize)
            .clamp(1, 4);
        let attached = self.running && self.rekordbox.is_some();
        let decks_available = if attached {
            self.keeper
                .as_ref()
                .map(|k| k.available_decks())
                .unwrap_or(0)
        } else {
            0
        };
        let connection_epoch = self
            .keeper
            .as_ref()
            .map(|k| k.connection_epoch())
            .unwrap_or(0);
        let master_deck = self
            .keeper
            .as_ref()
            .and_then(|k| k.master_deck())
            .filter(|&i| i < decks_available && i < decks_configured);
        let decks = self
            .keeper
            .as_ref()
            .map(|k| k.deck_snapshots())
            .unwrap_or_else(|| {
                (0..decks_configured)
                    .map(|index| DeckSnapshot {
                        index,
                        ..DeckSnapshot::default()
                    })
                    .collect()
            });

        let sample_valid = attached && decks.iter().any(|d| d.raw_position.is_some());
        self.history.observe(
            attached,
            connection_epoch,
            master_deck.and_then(|i| decks.get(i)),
        );
        if !attached {
            self.tick_metrics.reset_rate();
        }
        let modules = self
            .module_defs
            .iter()
            .map(|def| {
                let id = &def.config_name;
                let enabled = self
                    .config
                    .get_or_default_silent(&format!("{id}.enabled"), false);
                let active = self.keeper.as_ref().is_some_and(|k| k.has_module(id));
                let summary = self
                    .keeper
                    .as_ref()
                    .and_then(|k| k.module_status_summary(id))
                    .unwrap_or_else(|| route_summary(&self.config, id));
                let error = self.module_errors.get(id).cloned();

                ModuleStatus {
                    id: id.clone(),
                    name: def.pretty_name.clone(),
                    enabled,
                    active,
                    summary,
                    error,
                    health: self
                        .keeper
                        .as_ref()
                        .and_then(|k| k.module_health(id))
                        .unwrap_or_default(),
                }
            })
            .collect();

        let update = self.update_state.lock().unwrap_or_else(|e| e.into_inner());

        let mut snap = self.snapshot.write().unwrap_or_else(|e| e.into_inner());
        snap.running = self.running;
        snap.connection = self.connection.clone();
        snap.decks_configured = decks_configured;
        snap.master_deck = master_deck;
        snap.decks = decks;
        snap.modules = modules;
        snap.available_versions = self.available_versions.clone();
        snap.selected_version = self.selected_version.clone();
        snap.update_status = update.status.clone();
        snap.checking_updates = update.checking;
        snap.tick_count = self.total_ticks;
        snap.decks_available = decks_available;
        snap.source_build = self
            .rekordbox
            .as_ref()
            .and_then(|rb| rb.source_build())
            .map(str::to_string);
        snap.connection_epoch = connection_epoch;
        snap.configured_hz = self.update_rate;
        snap.observed_hz = self.tick_metrics.observed_hz;
        snap.output_offset_ms = self
            .config
            .get_or_default_silent("keeper.delay_compensation", 0.0);
        snap.missed_intervals = self.tick_metrics.missed_intervals;
        snap.tick_p50_ms = self.tick_metrics.p50_ms;
        snap.tick_p95_ms = self.tick_metrics.p95_ms;
        snap.tick_p99_ms = self.tick_metrics.p99_ms;
        snap.sample_valid = sample_valid;
        snap.history = self.history.entries.clone();
        snap.setlist_path = self
            .config
            .get_or_default_silent("setlist.enabled", false)
            .then(|| {
                self.config
                    .get_or_default_silent("setlist.filename", "setlist.txt".to_string())
            });
        snap.config_result = self.config_result.clone();
    }
}

fn route_summary(config: &Config, id: &str) -> String {
    match id {
        "osc" => config.get_or_default_silent("osc.destination", "127.0.0.1:4460".to_string()),
        "link" => "Local Link session".into(),
        "sacn" => format!(
            "{} · U{} ch{} · {}",
            config.get_or_default_silent("sacn.mode", "multicast".to_string()),
            config.get_or_default_silent("sacn.universe", 1u16),
            config.get_or_default_silent("sacn.start_channel", 1u16),
            config.get_or_default_silent("sacn.targets", "0.0.0.0".to_string())
        ),
        "file" => config.get_or_default_silent("file.filename", "current_track.txt".to_string()),
        "setlist" => config.get_or_default_silent("setlist.filename", "setlist.txt".to_string()),
        _ => String::new(),
    }
}

fn namespace_changed(old: &Config, new: &Config, ns: &str) -> bool {
    let prefix = format!("{ns}.");
    let old_ns: BTreeMap<&str, &str> = old
        .entries()
        .iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let new_ns: BTreeMap<&str, &str> = new
        .entries()
        .iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    old_ns != new_ns
}

pub(crate) fn cmp_versions(a: &str, b: &str) -> Ordering {
    let parse = |s: &str| -> Vec<u32> {
        s.split('.')
            .map(|part| part.parse::<u32>().unwrap_or(0))
            .collect()
    };
    parse(a).cmp(&parse(b)).then_with(|| a.cmp(b))
}

fn error_to_connection_state(e: &MemoryReadError) -> ConnectionState {
    match e.error_type {
        MemoryReadErrorType::ProcessNotFound => ConnectionState::Searching,
        MemoryReadErrorType::ReadMemoryFailed => {
            let detail = e
                .detail
                .clone()
                .unwrap_or_else(|| "Failed to read Rekordbox memory".to_string());
            let lower = detail.to_lowercase();
            let hint = if lower.contains("task access denied")
                || lower.contains("get-task-allow")
                || lower.contains("sudo")
            {
                Some(
                    "Re-sign Rekordbox with get-task-allow (./resign_rekordbox.sh) or run with elevated permissions."
                        .to_string(),
                )
            } else {
                Some(
                    "Check the selected built-in Rekordbox version in Setup and ensure a track is loaded."
                        .to_string(),
                )
            };
            ConnectionState::Error {
                message: detail,
                hint,
            }
        }
        MemoryReadErrorType::SnapshotFailed => ConnectionState::Error {
            message: e
                .detail
                .clone()
                .unwrap_or_else(|| "Failed to inspect Rekordbox process".to_string()),
            hint: Some("Ensure Rekordbox is running and has finished starting up.".to_string()),
        },
        _ => ConnectionState::Error {
            message: e
                .detail
                .clone()
                .unwrap_or_else(|| format!("{:?}", e.error_type)),
            hint: None,
        },
    }
}

fn run_update_check(logger: &ScopedLogger) -> UpdateCheckResult {
    let latest = check_app_release();
    let mut result = UpdateCheckResult {
        exe_up_to_date: false,
        latest_exe_version: None,
        message: String::new(),
    };
    match latest {
        Ok(version) => {
            result.exe_up_to_date = cmp_versions(&version, VERSION) != Ordering::Greater;
            result.message = if result.exe_up_to_date {
                format!("Phasepatch {VERSION} is current")
            } else {
                format!("Phasepatch {version} is available")
            };
            result.latest_exe_version = Some(version);
        }
        Err(error) => result.message = format!("Phasepatch release check unavailable ({error})"),
    }
    logger.info(&result.message);
    result
}

fn check_app_release() -> Result<String, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| "HTTP client unavailable")?;
    let response = client
        .get(RELEASE_URL)
        .send()
        .map_err(|_| "network request failed")?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    let tag = response
        .url()
        .path()
        .strip_prefix("/adityarathod/phasepatch/releases/tag/")
        .ok_or("No published release tag")?;
    let version = tag.strip_prefix('v').unwrap_or(tag);
    if version.split('.').count() != 3
        || !version.split('.').all(|part| part.parse::<u32>().is_ok())
    {
        return Err("Unrecognized release version".into());
    }
    Ok(version.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantic_version_sorting_orders_multi_digit_patch_correctly() {
        let mut versions = vec![
            "7.2.8".to_string(),
            "7.2.20".to_string(),
            "7.2.17".to_string(),
            "7.2.18".to_string(),
        ];
        versions.sort_by(|a, b| cmp_versions(b, a));
        assert_eq!(versions, vec!["7.2.20", "7.2.18", "7.2.17", "7.2.8"]);
    }

    #[test]
    fn engine_handle_start_stop_toggle_and_fast_shutdown() {
        let logger = Arc::new(Logger::new(false));
        let mut entries = HashMap::new();
        entries.insert("app.auto_update".into(), "false".into());
        entries.insert("keeper.decks".into(), "2".into());
        entries.insert("file.enabled".into(), "false".into());
        entries.insert("osc.enabled".into(), "false".into());
        entries.insert("link.enabled".into(), "false".into());
        entries.insert("sacn.enabled".into(), "false".into());
        entries.insert("setlist.enabled".into(), "false".into());
        let path = std::env::temp_dir().join(format!(
            "phasepatch-engine-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let output_path = path.with_extension("track.txt");
        entries.insert(
            "file.filename".into(),
            output_path.to_string_lossy().into_owned(),
        );
        let cfg = Config::from_map(entries, ScopedLogger::new(&logger, "Config"));
        let engine = EngineHandle::spawn_at(cfg, logger, path.clone());

        // Toggle file module on & verify snapshot updates quickly
        engine.send(EngineCommand::ToggleModule {
            id: "file".into(),
            enabled: true,
        });
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut file_active = false;
        while Instant::now() < deadline {
            let snap = engine.snapshot();
            if snap
                .modules
                .iter()
                .any(|m| m.id == "file" && m.enabled && m.active)
            {
                file_active = true;
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(file_active, "file module should activate on ToggleModule");

        // Stop and verify ConnectionState::Stopped
        engine.send(EngineCommand::Stop);
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut stopped = false;
        while Instant::now() < deadline {
            let snap = engine.snapshot();
            if !snap.running && snap.connection == ConnectionState::Stopped {
                stopped = true;
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(stopped, "engine should transition to Stopped quickly");

        // Shutdown should complete rapidly (well under 3s backoff)
        let shutdown_start = Instant::now();
        engine.shutdown();
        let _ = fs::remove_file(path);
        let _ = fs::remove_file(output_path);
        assert!(
            shutdown_start.elapsed() < Duration::from_millis(300),
            "shutdown took too long: {:?}",
            shutdown_start.elapsed()
        );
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod engine_regressions;

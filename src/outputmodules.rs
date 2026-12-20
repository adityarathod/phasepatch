use crate::beatkeeper::TrackInfo;
use crate::config::Config;
use crate::log::ScopedLogger;
use std::time::{Duration, Instant};

pub mod abletonlink;
pub mod display;
pub mod file;
pub mod osc;
pub mod sacn;
pub mod setlist;

/// Observed local activity. Successful UDP sends count kernel acceptance,
/// and Link counts local session commits, never remote synchronization.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModuleHealth {
    pub successful: u64,
    pub failures: u64,
    pub last_success: Option<Instant>,
    pub last_error: Option<String>,
    pub last_error_at: Option<Instant>,
    pub peer_count: Option<u64>,
}

impl ModuleHealth {
    pub fn record_success(&mut self) {
        self.successful = self.successful.saturating_add(1);
        self.last_success = Some(Instant::now());
    }

    pub fn record_failure(&mut self, message: String, logger: &ScopedLogger) {
        let now = Instant::now();
        if self.last_error.as_ref() != Some(&message)
            || self
                .last_error_at
                .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(5))
        {
            logger.err(&message);
        }
        self.failures = self.failures.saturating_add(1);
        self.last_error = Some(message);
        self.last_error_at = Some(now);
    }

    pub fn faulted(&self) -> bool {
        self.last_error_at.is_some() && self.last_error_at >= self.last_success
    }
}

pub trait OutputModule {
    fn pre_update(&mut self) {}

    fn master_deck_changed(&mut self, _deck: Option<usize>) {}

    fn bpm_changed(&mut self, _bpm: f32, _deck: usize) {}
    fn bpm_changed_master(&mut self, _bpm: f32) {}

    fn original_bpm_changed(&mut self, _bpm: f32, _deck: usize) {}
    fn original_bpm_changed_master(&mut self, _bpm: f32) {}

    fn beat_update(&mut self, _beat: f32, _deck: usize) {}
    fn beat_update_master(&mut self, _beat: f32) {}

    fn time_update(&mut self, _time: f32, _deck: usize) {}
    fn time_update_master(&mut self, _time: f32) {}

    fn track_changed(&mut self, _track: &TrackInfo, _deck: usize) {}
    fn track_changed_master(&mut self, _track: &TrackInfo) {}

    fn phrase_changed(&mut self, _phrase: &str, _deck: usize) {}
    fn phrase_changed_master(&mut self, _phrase: &str) {}

    fn next_phrase_changed(&mut self, _phrase: &str, _deck: usize) {}
    fn next_phrase_changed_master(&mut self, _phrase: &str) {}

    fn next_phrase_in(&mut self, _beats: i32, _deck: usize) {}
    fn next_phrase_in_master(&mut self, _beats: i32) {}

    fn slow_update(&mut self) {}

    fn status_summary(&self) -> Option<String> {
        None
    }

    fn health(&self) -> ModuleHealth {
        ModuleHealth::default()
    }
}

#[derive(Clone)]
pub struct ModuleDefinition {
    pub config_name: String,
    pub pretty_name: String,
    pub create: fn(Config, ScopedLogger) -> ModuleCreateOutput,
}

impl ModuleDefinition {
    pub fn new(
        confname: &str,
        prettyname: &str,
        create: fn(Config, ScopedLogger) -> ModuleCreateOutput,
    ) -> Self {
        ModuleDefinition {
            config_name: confname.to_string(),
            pretty_name: prettyname.to_string(),
            create,
        }
    }
}

pub type ModuleCreateOutput = Result<Box<dyn OutputModule>, String>;

pub fn gui_module_definitions() -> Vec<ModuleDefinition> {
    vec![
        ModuleDefinition::new("link", "Ableton Link", abletonlink::AbletonLink::create),
        ModuleDefinition::new("osc", "OSC", osc::Osc::create),
        ModuleDefinition::new("sacn", "sACN", sacn::Sacn::create),
        ModuleDefinition::new("file", "File", file::File::create),
        ModuleDefinition::new("setlist", "Setlist", setlist::Setlist::create),
    ]
}

pub fn all_module_definitions() -> Vec<ModuleDefinition> {
    let mut defs = gui_module_definitions();
    defs.push(ModuleDefinition::new(
        "display",
        "Live Display",
        display::Display::create,
    ));
    defs
}

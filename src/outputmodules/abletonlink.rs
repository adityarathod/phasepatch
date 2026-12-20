use rusty_link::{AblLink, SessionState};

use crate::{config::Config, log::ScopedLogger, outputmodules::OutputModule};

use super::{ModuleCreateOutput, ModuleHealth};

pub struct AbletonLink {
    link: AblLink,
    state: SessionState,
    last_num_links: u64,
    logger: ScopedLogger,
    last_beat: f32,
    cumulative_error: f32,
    cumulative_error_tolerance: f32,
    health: ModuleHealth,
}

impl AbletonLink {
    pub fn create(conf: Config, logger: ScopedLogger) -> ModuleCreateOutput {
        Ok(Box::new(Self::new(conf, logger, true)))
    }

    fn new(conf: Config, logger: ScopedLogger, enabled: bool) -> Self {
        let link = AblLink::new(120.);
        link.enable(false);

        let mut state = SessionState::new();
        link.capture_app_session_state(&mut state);

        link.enable(enabled);

        AbletonLink {
            link,
            state,
            last_num_links: 9999,
            logger,
            last_beat: 0.,
            cumulative_error: 0.0,
            cumulative_error_tolerance: conf.get_or_default("cumulative_error_tolerance", 0.05),
            health: ModuleHealth::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::Logger;
    use std::{collections::HashMap, sync::Arc};

    #[test]
    fn local_link_session_commits_and_free_runs_without_master_motion() {
        let logger = ScopedLogger::new(&Arc::new(Logger::new(false)), "link test");
        let config = Config::from_map(HashMap::new(), logger.clone());
        // Keep network discovery disabled so testing phase corrections cannot
        // alter a real Link session on the operator's network.
        let mut output = AbletonLink::new(config, logger, false);
        assert_eq!(output.health().peer_count, Some(0));
        assert_eq!(output.health().successful, 0);
        output.bpm_changed_master(126.);
        assert_eq!(output.state.tempo(), 126.);
        assert_eq!(output.health().successful, 1);

        let clock = output.link.clock_micros();
        let beat = output.state.beat_at_time(clock, 4.0).rem_euclid(4.0) as f32 + 1.0;
        output.beat_update_master(beat);
        let committed = output.health();
        assert_eq!(committed.successful, 2);
        assert!(committed.last_success.is_some());
        for _ in 0..100 {
            output.beat_update_master(beat);
        }
        assert_eq!(output.health(), committed);

        let clock = output.link.clock_micros();
        let initial = output.state.beat_at_time(clock, 4.0);
        output.master_deck_changed(None);
        let final_beat = output.state.beat_at_time(clock + 1_000_000, 4.0);
        assert!((final_beat - initial - 126. / 60.).abs() < 0.0001);
        assert_eq!(output.state.tempo(), 126.);
        assert_eq!(output.health(), committed);

        let mut captured = SessionState::new();
        output.link.capture_app_session_state(&mut captured);
        assert_eq!(captured.tempo(), 126.);
    }
}

impl Drop for AbletonLink {
    fn drop(&mut self) {
        self.link.enable(false);
    }
}

impl OutputModule for AbletonLink {
    fn bpm_changed_master(&mut self, bpm: f32) {
        self.state.set_tempo(bpm as f64, self.link.clock_micros());
        self.link.commit_app_session_state(&self.state);
        self.health.record_success();
    }

    fn beat_update_master(&mut self, beat: f32) {
        // Let link free-wheel if not playing
        if self.last_beat == beat {
            return;
        }
        // let target_beat = (beat as f64) % 4.;

        let link_beat = self.state.beat_at_time(self.link.clock_micros(), 4.0) as f32;
        let diff = (link_beat - beat + 2.0) % 4.0 - 2.0;
        // println!("{diff}");
        self.cumulative_error += diff;
        // println!("cumerr {}", self.cumulative_error);
        if self.cumulative_error.abs() > self.cumulative_error_tolerance {
            self.cumulative_error = 0.0;
            // println!("SET -----------------------------------------------------");
            self.state
                .force_beat_at_time(beat.into(), self.link.clock_micros() as i64, 4.);
            self.link.commit_app_session_state(&self.state);
            self.health.record_success();
        }
        self.last_beat = beat;
    }

    fn slow_update(&mut self) {
        let num_links = self.link.num_peers();
        if num_links != self.last_num_links {
            self.last_num_links = num_links;
            self.logger.info(&format!("Link peers: {num_links}"));
        }
    }

    fn status_summary(&self) -> Option<String> {
        let peers = self.link.num_peers();
        Some(format!(
            "{} peer{}",
            peers,
            if peers == 1 { "" } else { "s" }
        ))
    }

    fn health(&self) -> ModuleHealth {
        let mut health = self.health.clone();
        health.peer_count = Some(self.link.num_peers());
        health
    }
}

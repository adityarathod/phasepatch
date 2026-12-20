use crate::beatkeeper::TrackInfo;
use crate::config::Config;
use crate::log::ScopedLogger;
use crate::outputmodules::OutputModule;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{ModuleCreateOutput, ModuleHealth};

pub struct Setlist {
    start_time: u64,
    logger: ScopedLogger,
    stopped: bool,
    filename: String,
    separator: String,
    last_logged_track: Option<TrackInfo>,
    last_logged_entry: Option<String>,
    health: ModuleHealth,
}

impl Setlist {
    pub fn create(config: Config, logger: ScopedLogger) -> ModuleCreateOutput {
        let filename = config.get_or_default("filename", "setlist.txt".to_string());

        let mut setlist = Setlist {
            filename,
            separator: config.get_or_default("separator", " - ".to_string()),
            stopped: true,
            start_time: 0,
            logger: logger.clone(),
            last_logged_track: None,
            last_logged_entry: None,
            health: ModuleHealth::default(),
        };

        match File::open(&setlist.filename) {
            Ok(file) => {
                let reader = io::BufReader::new(file);
                let mut lines = reader.lines();
                if let Some(Ok(first_line)) = lines.next() {
                    if let Ok(time) = first_line.trim().parse::<u64>() {
                        setlist.stopped = false;
                        setlist.start_time = time;
                        let elapsed = setlist.get_seconds().saturating_sub(time);
                        setlist.logger.info(&format!(
                            "Continuing setlist started {} ago",
                            Setlist::to_timestamp(elapsed)
                        ));
                    }
                }

                if setlist.stopped {
                    let msg = format!(
                        "Setlist file '{}' exists, but has an invalid header",
                        setlist.filename
                    );
                    logger.err(&msg);
                    return Err(msg);
                }

                // Capture last logged entry suffix to avoid duplicate lines across reloads
                let mut last_non_empty: Option<String> = None;
                for line in lines.flatten() {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        last_non_empty = Some(trimmed.to_string());
                    }
                }
                if let Some(last) = last_non_empty {
                    if let Some((_, rest)) = last.split_once(' ') {
                        setlist.last_logged_entry = Some(rest.to_string());
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                setlist
                    .logger
                    .info("No setlist file found, starting new setlist");
                setlist.start_time = setlist.get_seconds();
                match OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&setlist.filename)
                {
                    Ok(mut file) => {
                        if let Err(e) = writeln!(file, "{}", setlist.start_time) {
                            let msg = format!(
                                "Failed to write to setlist file '{}': {e}",
                                setlist.filename
                            );
                            logger.err(&msg);
                            return Err(msg);
                        } else {
                            setlist.stopped = false;
                            setlist.health.record_success();
                        }
                    }
                    Err(e) => {
                        let msg =
                            format!("Failed to create setlist file '{}': {e}", setlist.filename);
                        logger.err(&msg);
                        return Err(msg);
                    }
                }
            }
            Err(e) => {
                let msg = format!("Failed to read setlist file '{}': {e}", setlist.filename);
                logger.err(&msg);
                return Err(msg);
            }
        }

        Ok(Box::new(setlist))
    }

    fn get_seconds(&self) -> u64 {
        if let Ok(d) = SystemTime::now().duration_since(UNIX_EPOCH) {
            return d.as_secs();
        }
        self.logger.err("Time went backwards");
        0
    }

    fn to_timestamp(seconds: u64) -> String {
        let hours = seconds / 3600;
        let minutes = (seconds % 3600) / 60;
        let seconds = seconds % 60;
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    }
}

impl OutputModule for Setlist {
    fn track_changed_master(&mut self, track: &TrackInfo) {
        if self.stopped || *track == TrackInfo::default() {
            return;
        }
        if self.last_logged_track.as_ref() == Some(track) {
            return;
        }
        let entry = format!("{} {} {}", track.artist, self.separator, track.title);
        if self.last_logged_entry.as_deref() == Some(entry.as_str()) {
            self.last_logged_track = Some(track.clone());
            return;
        }

        match OpenOptions::new()
            .read(false)
            .append(true)
            .open(&self.filename)
        {
            Ok(mut file) => {
                let elapsed_time = self.get_seconds().saturating_sub(self.start_time);

                match writeln!(file, "{} {}", Self::to_timestamp(elapsed_time), entry) {
                    Ok(()) => {
                        self.health.record_success();
                        self.last_logged_track = Some(track.clone());
                        self.last_logged_entry = Some(entry);
                    }
                    Err(e) => {
                        self.health.record_failure(
                            format!("Failed to write to setlist file: {e}"),
                            &self.logger,
                        );
                    }
                }
            }
            Err(e) => self.health.record_failure(
                format!("Failed to open setlist file for writing: {e}"),
                &self.logger,
            ),
        }
    }

    fn status_summary(&self) -> Option<String> {
        Some(self.filename.clone())
    }

    fn health(&self) -> ModuleHealth {
        self.health.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::Logger;
    use std::{collections::HashMap, fs, sync::Arc};

    #[test]
    fn append_resume_deduplication_and_failure_status() {
        let logger = ScopedLogger::new(&Arc::new(Logger::new(false)), "setlist test");
        let path = std::env::temp_dir().join(format!(
            "phasepatch-setlist-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let conf = Config::from_map(
            HashMap::from([
                ("filename".into(), path.to_string_lossy().into_owned()),
                ("separator".into(), "-".into()),
            ]),
            logger.clone(),
        );
        let first = TrackInfo {
            title: "First".into(),
            artist: "Artist".into(),
            album: "Album".into(),
        };
        let second = TrackInfo {
            title: "Second".into(),
            ..first.clone()
        };
        let mut output = Setlist::create(conf.clone(), logger.clone()).unwrap();
        output.track_changed_master(&first);
        output.track_changed_master(&first);
        assert_eq!(output.health().successful, 2); // timestamp header and one track
        drop(output);
        let mut resumed = Setlist::create(conf, logger).unwrap();
        resumed.track_changed_master(&first);
        resumed.track_changed_master(&second);
        let result = fs::read_to_string(&path).unwrap();
        let lines: Vec<_> = result.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].parse::<u64>().is_ok());
        assert!(lines[1].ends_with(" Artist - First"));
        assert!(lines[2].ends_with(" Artist - Second"));
        assert_eq!(resumed.health().successful, 1);
        fs::remove_file(&path).unwrap();
        resumed.track_changed_master(&first);
        assert_eq!(resumed.health().failures, 1);
        assert!(resumed.health().faulted());
    }
}

use std::fs;
use std::path::Path;

use crate::{config::Config, log::ScopedLogger};

use super::{ModuleCreateOutput, ModuleHealth, OutputModule};

pub struct File {
    filename: String,
    logger: ScopedLogger,
    health: ModuleHealth,
}

impl File {
    pub fn create(conf: Config, logger: ScopedLogger) -> ModuleCreateOutput {
        let filename = conf.get_or_default("filename", "current_track.txt".to_string());
        let path = Path::new(&filename);
        if path.is_dir() {
            return Err(format!("Output path '{}' is a directory", filename));
        }
        if let Some(parent) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
            if !parent.is_dir() {
                return Err(format!(
                    "Output directory '{}' is unavailable",
                    parent.display()
                ));
            }
        }
        Ok(Box::new(File {
            filename,
            logger,
            health: ModuleHealth::default(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{beatkeeper::TrackInfo, log::Logger};
    use std::{
        collections::HashMap,
        sync::Arc,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn file_contents_and_local_write_status() {
        let logger = ScopedLogger::new(&Arc::new(Logger::new(false)), "file test");
        let path = std::env::temp_dir().join(format!(
            "phasepatch-file-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config = Config::from_map(
            HashMap::from([("filename".into(), path.to_string_lossy().into_owned())]),
            logger.clone(),
        );
        let mut output = File::create(config, logger).unwrap();
        assert_eq!(output.health().successful, 0);
        let track = TrackInfo {
            title: "Track".into(),
            artist: "Artist".into(),
            album: "Album".into(),
        };
        output.track_changed_master(&track);
        assert_eq!(fs::read_to_string(&path).unwrap(), "Track\nArtist\nAlbum");
        assert_eq!(output.health().successful, 1);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        output.track_changed_master(&track);
        assert_eq!(output.health().failures, 1);
        assert!(output.health().faulted());
        fs::remove_dir(path).unwrap();
    }
}
impl OutputModule for File {
    fn track_changed_master(&mut self, track: &crate::beatkeeper::TrackInfo) {
        match fs::write(
            &self.filename,
            format!("{}\n{}\n{}", track.title, track.artist, track.album),
        ) {
            Ok(()) => self.health.record_success(),
            Err(e) => self
                .health
                .record_failure(format!("Failed to write to file: {e}"), &self.logger),
        }
    }

    fn status_summary(&self) -> Option<String> {
        Some(self.filename.clone())
    }

    fn health(&self) -> ModuleHealth {
        self.health.clone()
    }
}

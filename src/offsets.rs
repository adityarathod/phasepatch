use std::{collections::HashMap, fs::File, io::Read};
use crate::memory::Pointer;

use crate::log::ScopedLogger;

impl RekordboxOffsets {
    pub fn from_lines(lines: &[String], logger: &ScopedLogger) -> Result<RekordboxOffsets, String> {
        let mut rows = lines.iter().peekable();

        let rb_version = rows.next().ok_or("No lines left")?.to_string();

        logger.debug("Masterdeck index");
        let masterdeck_index = MasterDeckOffset::from_string(
            rows.next().ok_or("Missing masterdeck index pointer")?,
            logger,
        )?;

        let mut sample_position = vec![];
        let mut current_bpm = vec![];
        let mut track_info = vec![];
        let mut anlz_path = vec![];

        while rows.peek().is_some() {
            logger.debug("Current BPM");
            current_bpm.push(Pointer::from_string(
                rows.next().ok_or("Missing BPM pointer")?,
                logger,
            )?);
            logger.debug("Sample position");
            sample_position.push(Pointer::from_string(
                rows.next().ok_or("Missing sample position pointer")?,
                logger,
            )?);
            logger.debug("Track info");
            track_info.push(Pointer::from_string(
                rows.next().ok_or("Missing track info pointer")?,
                logger,
            )?);
            logger.debug("ANLZ path");
            anlz_path.push(Pointer::from_string(
                rows.next().ok_or("Missing ANLZ path pointer")?,
                logger,
            )?);
        }

        Ok(RekordboxOffsets {
            rbversion: rb_version,
            sample_position,
            current_bpm,
            masterdeck_index,
            track_info,
            anlz_path,
        })
    }

    pub fn from_file(
        name: &str,
        logger: ScopedLogger,
    ) -> Result<HashMap<String, RekordboxOffsets>, String> {
        let Ok(mut file) = File::open(name) else {
            return Err(format!("Could not open offset file {name}"));
        };
        let mut contents = String::new();
        if file.read_to_string(&mut contents).is_err() {
            return Err(format!("Could not read offset file {name}"));
        }
        drop(file);

        let mut empty_line_count = 0;

        let mut map = HashMap::new();

        let mut lines = vec![];
        for line in contents.lines() {
            if line.is_empty() {
                empty_line_count += 1;
                if empty_line_count >= 2 && !lines.is_empty() {
                    let offsets = RekordboxOffsets::from_lines(&lines, &logger)?;
                    map.insert(offsets.rbversion.clone(), offsets);
                    lines.clear();
                }
            } else {
                empty_line_count = 0;
                if !line.starts_with('#') {
                    lines.push(line.to_string());
                }
            }
        }

        Ok(map)
    }
}

#[derive(Clone, Debug)]
pub struct RekordboxOffsets {
    pub rbversion: String,
    pub masterdeck_index: MasterDeckOffset,
    pub sample_position: Vec<Pointer>,
    pub current_bpm: Vec<Pointer>,
    pub track_info: Vec<Pointer>,
    pub anlz_path: Vec<Pointer>,
}

/// Older versions expose a byte index. Newer versions identify the master by
/// object identity: read the current pointer, then compare deck object addresses.
#[derive(Clone, Debug, PartialEq)]
pub enum MasterDeckOffset {
    Index(Pointer),
    PointerMatch { current: Pointer, decks: [Pointer; 4] },
}

impl MasterDeckOffset {
    fn from_string(input: &str, logger: &ScopedLogger) -> Result<Self, String> {
        let Some(paths) = input.strip_prefix("match ") else {
            return Pointer::from_string(input, logger).map(Self::Index);
        };
        let paths = paths.split('|').map(str::trim).collect::<Vec<_>>();
        if paths.len() != 5 || paths.iter().any(|path| path.is_empty()) {
            return Err("Master pointer match requires a current pointer and four deck chains, separated by |".into());
        }
        let current = Pointer::from_string(paths[0], logger)?;
        let decks = paths[1..]
            .iter()
            .map(|path| Pointer::from_string(path, logger))
            .collect::<Result<Vec<_>, _>>()?
            .try_into()
            .map_err(|_| "Master pointer match requires four deck chains")?;
        Ok(Self::PointerMatch { current, decks })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::Logger;
    use std::rc::Rc;

    fn logger() -> ScopedLogger {
        ScopedLogger::new(&Rc::new(Logger::new(false)), "offset test")
    }

    #[test]
    fn master_formats_keep_pointer_values_and_object_addresses_distinct() {
        let log = logger();
        assert_eq!(
            MasterDeckOffset::from_string("4EF7128 20 278 124", &log).unwrap(),
            MasterDeckOffset::Index(Pointer::new(vec![0x4EF7128, 0x20, 0x278], 0x124))
        );
        let parsed = MasterDeckOffset::from_string(
            "match 574B9D0 C8 448 188 | 56ABE20 0 2D8 C0 | 56ABE20 8 2D8 C0 | 56ABE20 10 2D8 C0 | 56ABE20 18 2D8 C0",
            &log,
        ).unwrap();
        let MasterDeckOffset::PointerMatch { current, decks } = parsed else {
            panic!("expected pointer matching");
        };
        assert_eq!(current.final_offset, 0x188);
        assert_eq!(decks[1], Pointer::new(vec![0x56ABE20, 8, 0x2D8], 0xC0));
    }

    #[test]
    fn incomplete_or_invalid_master_matches_are_rejected() {
        for line in [
            "match 10 | 20 | 30",
            "match 10 | 20 | 30 | 40 |",
            "match 10 | 20 | 30 | 40 | xyz",
            "match 10 | 20 | 30 | 40 | 50 | 60",
        ] {
            assert!(MasterDeckOffset::from_string(line, &logger()).is_err());
        }
    }
}





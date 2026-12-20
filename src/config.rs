use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::net::{IpAddr, SocketAddr};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::log::ScopedLogger;

#[derive(Clone)]
pub struct Config {
    entries: HashMap<String, String>,
    namespace: Option<String>,
    pub logger: ScopedLogger,
}

impl Config {
    pub fn read(logger: ScopedLogger) -> Config {
        Self::read_from("config", logger)
    }

    pub fn read_from(path: impl AsRef<Path>, logger: ScopedLogger) -> Self {
        let mut config = HashMap::new();
        if let Ok(src) = fs::read_to_string(path.as_ref()) {
            for line in src.lines() {
                let line = line.trim();
                if line.starts_with('#') || line.is_empty() {
                    continue;
                }
                let splitindex = line.find(' ').unwrap_or(line.len());
                let key = &line[..splitindex];
                let value = &line[(splitindex + 1).min(line.len())..]; // Keys without values are simply blank
                config.insert(key.to_string(), value.to_string());
            }
            if config.is_empty() {
                logger.warn("Configuration is empty");
            }
        } else {
            logger.warn("Config file not found");
        }
        Config {
            entries: config,
            namespace: None,
            logger,
        }
    }

    pub fn from_map(entries: HashMap<String, String>, logger: ScopedLogger) -> Self {
        Config {
            entries,
            namespace: None,
            logger,
        }
    }

    pub fn entries(&self) -> &HashMap<String, String> {
        &self.entries
    }

    fn full_key(&self, key: &str) -> String {
        if let Some(namespace) = &self.namespace {
            format!("{namespace}.{key}")
        } else {
            key.to_string()
        }
    }

    pub fn get_raw(&self, key: &str) -> Option<&str> {
        let full = self.full_key(key);
        self.entries.get(&full).map(String::as_str)
    }

    pub fn set(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key = key.into();
        let full = self.full_key(&key);
        self.entries.insert(full, value.into());
    }

    pub fn get_or_default<T: std::str::FromStr>(&self, key: &str, default: T) -> T {
        if let Some(val) = self.get(key) {
            val
        } else {
            default
        }
    }

    pub fn get_or_default_silent<T: std::str::FromStr>(&self, key: &str, default: T) -> T {
        let full = self.full_key(key);
        if let Some(val) = self.entries.get(&full) {
            if let Ok(parsed) = val.parse::<T>() {
                return parsed;
            }
        }
        default
    }

    pub fn get<T: std::str::FromStr>(&self, key: &str) -> Option<T> {
        let key = self.full_key(key);
        if let Some(val) = self.entries.get(&key) {
            if let Ok(val) = val.parse::<T>() {
                Some(val)
            } else {
                self.logger
                    .err(&format!("Invalid value {val} for key '{key}'"));
                None
            }
        } else {
            self.logger.warn(&format!("Missing config key '{key}'"));
            None
        }
    }

    pub fn reduce_to_namespace(&self, namespace: &str) -> Config {
        Config {
            entries: self.entries.clone(),
            namespace: Some(namespace.to_string()),
            logger: self.logger.clone(),
        }
    }

    /// Validate edited settings and all settings of an affected enabled output.
    /// Older configs may omit keys, and unrelated legacy keys are retained.
    pub fn validate_changes(&self, previous: &Config) -> Result<(), String> {
        let affected_enabled: HashSet<&str> = self
            .entries
            .iter()
            .filter_map(|(key, value)| {
                let (scope, _) = key.split_once('.')?;
                (previous.get_raw(key) != Some(value.as_str())
                    && self.get_or_default_silent(&format!("{scope}.enabled"), false))
                .then_some(scope)
            })
            .collect();
        for (key, value) in &self.entries {
            let affected = key
                .split_once('.')
                .is_some_and(|(scope, _)| affected_enabled.contains(scope));
            if !affected && previous.get_raw(key) == Some(value.as_str()) {
                continue;
            }
            if key.is_empty()
                || key.contains(char::is_whitespace)
                || key.starts_with('#')
                || value.contains(['\n', '\r', '\0'])
            {
                return Err("Configuration keys and values must fit on a single line".into());
            }
            validate_field(key, value).map_err(|error| format!("{key}: {error}"))?;
        }

        let mode = self.get_raw("sacn.mode").unwrap_or("multicast");
        if mode.eq_ignore_ascii_case("unicast")
            && (previous.get_raw("sacn.mode") != self.get_raw("sacn.mode")
                || previous.get_raw("sacn.targets") != self.get_raw("sacn.targets")
                || affected_enabled.contains("sacn"))
            && self.get_raw("sacn.targets").unwrap_or("").trim().is_empty()
        {
            return Err("sacn.targets: unicast requires at least one target".into());
        }
        Ok(())
    }

    pub fn save_preserving_comments(&self, path: impl AsRef<Path>) -> std::io::Result<()> {
        let path = path.as_ref();
        let existing = match fs::read_to_string(path) {
            Ok(content) => Some(content),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let mut written_keys: HashSet<String> = HashSet::new();
        let mut out_lines: Vec<String> = Vec::new();

        if let Some(content) = existing {
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    out_lines.push(line.to_string());
                    continue;
                }
                let splitindex = trimmed.find(' ').unwrap_or(trimmed.len());
                let key = &trimmed[..splitindex];
                if let Some(value) = self.entries.get(key) {
                    written_keys.insert(key.to_string());
                    out_lines.push(format_config_line(key, value));
                } else {
                    out_lines.push(line.to_string());
                }
            }
        }

        let mut new_keys: Vec<(&String, &String)> = self
            .entries
            .iter()
            .filter(|(k, _)| !written_keys.contains(k.as_str()))
            .collect();
        new_keys.sort_by(|(a, _), (b, _)| a.cmp(b));

        for (key, value) in new_keys {
            out_lines.push(format_config_line(key, value));
        }

        let mut output = out_lines.join("\n");
        if !output.is_empty() {
            output.push('\n');
        }
        // Follow an existing symlink as the legacy writer did. Stage beside the
        // actual destination so rename is atomic even across mount points.
        let canonical = if fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink()) {
            Some(fs::canonicalize(path)?)
        } else {
            None
        };
        let path = canonical.as_deref().unwrap_or(path);
        atomic_write(path, output.as_bytes())
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    let filename = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Missing filename"))?;
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    let (temp, mut file) = loop {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let temp = directory.join(format!(
            ".{}.{}.{}.tmp",
            filename.to_string_lossy(),
            std::process::id(),
            id
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        options.mode(0o600);
        match options.open(&temp) {
            Ok(file) => break (temp, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let result = (|| {
        if let Ok(metadata) = fs::metadata(path) {
            file.set_permissions(metadata.permissions())?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn integer(value: &str, min: u64, max: u64) -> Result<(), String> {
    match value.parse::<u64>() {
        Ok(n) if (min..=max).contains(&n) => Ok(()),
        _ => Err(format!("expected an integer between {min} and {max}")),
    }
}

fn number(value: &str, min: f64, max: f64) -> Result<(), String> {
    match value.parse::<f64>() {
        Ok(n) if n.is_finite() && (min..=max).contains(&n) => Ok(()),
        _ => Err(format!("expected a finite number between {min} and {max}")),
    }
}

fn osc_endpoint(value: &str, source: bool) -> Result<(), String> {
    let invalid = || "expected an IP address or hostname with a valid port".to_string();
    if let Ok(addr) = value.parse::<SocketAddr>() {
        return (source || addr.port() != 0)
            .then_some(())
            .ok_or_else(invalid);
    }
    let (host, port) = value.rsplit_once(':').ok_or_else(invalid)?;
    if host.is_empty()
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
        || !port.parse::<u16>().is_ok_and(|p| source || p != 0)
    {
        return Err(invalid());
    }
    Ok(())
}

fn validate_field(key: &str, value: &str) -> Result<(), String> {
    match key {
        "keeper.decks" => integer(value, 1, 4),
        "keeper.update_rate" => integer(value, 1, 1000),
        "keeper.slow_update_every_nth" => integer(value, 1, 10_000),
        // Stay well inside the i64 sample-position representation.
        "keeper.delay_compensation" => number(value, -1e12, 1e12),
        "keeper.keep_warm"
        | "app.debug"
        | "app.auto_update"
        | "link.enabled"
        | "osc.enabled"
        | "sacn.enabled"
        | "file.enabled"
        | "setlist.enabled"
        | "osc.trigger_autorelease"
        | "osc.msg.master/time"
        | "osc.msg.master/phrase"
        | "osc.msg.n/time"
        | "osc.msg.n/phrase" => value
            .parse::<bool>()
            .map(|_| ())
            .map_err(|_| "expected true or false".into()),
        "link.cumulative_error_tolerance" => number(value, 0., f32::MAX as f64),
        "osc.source" => osc_endpoint(value, true),
        "osc.destination" => osc_endpoint(value, false),
        "osc.send_every_nth" => integer(value, 1, i32::MAX as u64),
        "osc.metadata_interval" => {
            let valid = value.parse::<f64>().ok().is_some_and(|n| {
                n == 0.0
                    || (n.is_finite()
                        && n > 0.0
                        && Duration::try_from_secs_f64(n).is_ok_and(|d| !d.is_zero()))
            });
            valid
                .then_some(())
                .ok_or_else(|| "expected zero or a positive representable number of seconds".into())
        }
        "osc.phrase_output_format" => matches!(value, "string" | "int" | "float")
            .then_some(())
            .ok_or_else(|| "expected string, int or float".into()),
        "osc.msg.master/beat/subdiv"
        | "osc.msg.master/beat/trigger"
        | "osc.msg.n/beat/subdiv"
        | "osc.msg.n/beat/trigger" => {
            let valid = value.trim().is_empty()
                || value.split(',').all(|period| {
                    period
                        .trim()
                        .parse::<f32>()
                        .is_ok_and(|n| n.is_finite() && n > 0.)
                });
            valid.then_some(()).ok_or_else(|| {
                "expected comma-separated positive finite beat periods (or empty)".into()
            })
        }
        "sacn.mode" => (value.eq_ignore_ascii_case("unicast")
            || value.eq_ignore_ascii_case("multicast"))
        .then_some(())
        .ok_or_else(|| "expected multicast or unicast".into()),
        "sacn.source" => (value.parse::<IpAddr>().is_ok() || value.parse::<SocketAddr>().is_ok())
            .then_some(())
            .ok_or_else(|| "expected an IP address or IP:port".into()),
        "sacn.targets" => {
            let valid = value.trim().is_empty()
                || value.split(',').all(|target| {
                    let target = target.trim();
                    target.parse::<IpAddr>().is_ok()
                        || target
                            .parse::<SocketAddr>()
                            .is_ok_and(|addr| addr.port() != 0)
                });
            valid
                .then_some(())
                .ok_or_else(|| "expected comma-separated IPv4 or IP:port targets".into())
        }
        "sacn.universe" => integer(value, 1, 63999),
        "sacn.start_channel" => integer(value, 1, 511),
        "sacn.priority" => integer(value, 1, 200),
        "sacn.source_name" => (!value.is_empty() && value.is_ascii() && value.len() <= 63)
            .then_some(())
            .ok_or_else(|| "expected 1–63 ASCII characters".into()),
        "file.filename" | "setlist.filename" => (!value.trim().is_empty())
            .then_some(())
            .ok_or_else(|| "expected a file path".into()),
        _ => Ok(()),
    }
}

fn format_config_line(key: &str, value: &str) -> String {
    if value.is_empty() {
        key.to_string()
    } else {
        format!("{key} {value}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::Logger;
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn assert_send_sync<T: Send + Sync>() {}

    fn test_logger() -> ScopedLogger {
        ScopedLogger::new(&Arc::new(Logger::new(false)), "ConfigTest")
    }

    fn temp_config_path(suffix: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "rkbx_link_config_{}_{}_{}.conf",
            std::process::id(),
            nanos,
            suffix
        ))
    }

    #[test]
    fn config_is_send_sync() {
        assert_send_sync::<Config>();
    }

    #[test]
    fn save_preserving_comments_updates_in_place_and_appends_new_keys() {
        let path = temp_config_path("preserve");
        let original = "\
# Header comment
# Second comment
app.licensekey evaluation
app.yes_to_all false
vendor.legacy_setting keep me

# == Beatkeeper ==
keeper.decks 2
keeper.update_rate 120

# Blank value key
osc.msg.n/beat/subdiv
osc.enabled true
";
        fs::write(&path, original).unwrap();

        let mut cfg = Config::read_from(&path, test_logger());
        assert_eq!(cfg.get_raw("keeper.decks"), Some("2"));
        assert_eq!(cfg.get_raw("osc.msg.n/beat/subdiv"), Some(""));

        cfg.set("keeper.decks", "4");
        cfg.set("osc.enabled", "false");
        cfg.set("link.enabled", "true");
        cfg.set("aaa.new_blank", "");

        cfg.save_preserving_comments(&path).unwrap();

        let saved = fs::read_to_string(&path).unwrap();
        let expected = "\
# Header comment
# Second comment
app.licensekey evaluation
app.yes_to_all false
vendor.legacy_setting keep me

# == Beatkeeper ==
keeper.decks 4
keeper.update_rate 120

# Blank value key
osc.msg.n/beat/subdiv
osc.enabled false
aaa.new_blank
link.enabled true
";
        assert_eq!(saved, expected);

        let reloaded = Config::read_from(&path, test_logger());
        assert_eq!(reloaded.get_or_default_silent("keeper.decks", 0usize), 4);
        assert_eq!(reloaded.get_or_default_silent("osc.enabled", true), false);
        assert_eq!(reloaded.get_or_default_silent("link.enabled", false), true);
        assert_eq!(reloaded.get_raw("aaa.new_blank"), Some(""));
        assert_eq!(reloaded.get_raw("osc.msg.n/beat/subdiv"), Some(""));
        assert_eq!(reloaded.get_raw("app.licensekey"), Some("evaluation"));
        assert_eq!(reloaded.get_raw("app.yes_to_all"), Some("false"));
        assert_eq!(reloaded.get_raw("vendor.legacy_setting"), Some("keep me"));

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn save_preserving_comments_creates_new_file_when_missing() {
        let path = temp_config_path("newfile");
        let _ = fs::remove_file(&path);

        let mut map = HashMap::new();
        map.insert("keeper.decks".to_string(), "2".to_string());
        map.insert("app.debug".to_string(), "true".to_string());
        let cfg = Config::from_map(map, test_logger());

        cfg.save_preserving_comments(&path).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert_eq!(saved, "app.debug true\nkeeper.decks 2\n");

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn config_validation_preserves_unrelated_legacy_and_unknown_keys() {
        let mut previous = Config::from_map(
            HashMap::from([
                ("keeper.decks".into(), "1".into()),
                ("osc.enabled".into(), "false".into()),
                ("osc.destination".into(), "invalid".into()),
                ("vendor.new_setting".into(), "keep me".into()),
            ]),
            test_logger(),
        );
        let mut draft = previous.clone();
        draft.set("keeper.decks", "3");
        assert!(draft.validate_changes(&previous).is_ok());
        assert_eq!(draft.get_raw("vendor.new_setting"), Some("keep me"));
        draft.set("osc.enabled", "true");
        assert!(draft
            .validate_changes(&previous)
            .unwrap_err()
            .contains("osc.destination"));
        previous.set("osc.destination", "127.0.0.1:9000");
        draft.set("osc.destination", "localhost:9001");
        assert!(draft.validate_changes(&previous).is_ok());
    }

    #[test]
    fn malformed_edits_are_rejected() {
        let previous = Config::from_map(HashMap::new(), test_logger());
        for (key, value) in [
            ("keeper.decks", "0"),
            ("keeper.update_rate", "1001"),
            ("keeper.delay_compensation", "nan"),
            ("osc.msg.n/beat/subdiv", "1,0"),
            ("osc.metadata_interval", "inf"),
            ("osc.destination", "localhost:0"),
            ("sacn.priority", "201"),
            ("sacn.start_channel", "512"),
            ("sacn.universe", "64000"),
            ("sacn.targets", "invalid"),
            ("sacn.mode", "unicast"),
            ("file.filename", ""),
            ("setlist.separator", "-\nkeeper.decks 2"),
        ] {
            let mut draft = previous.clone();
            draft.set(key, value);
            assert!(
                draft.validate_changes(&previous).is_err(),
                "accepted {key} = {value}"
            );
        }
    }

    #[test]
    fn single_key_atomic_save_preserves_external_edits() {
        let path = temp_config_path("external");
        fs::write(
            &path,
            "# external\nkeeper.decks 3\nosc.enabled false\nnew.flag value\n",
        )
        .unwrap();
        let patch = Config::from_map(
            HashMap::from([("osc.enabled".into(), "true".into())]),
            test_logger(),
        );
        patch.save_preserving_comments(&path).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# external\nkeeper.decks 3\nosc.enabled true\nnew.flag value\n"
        );
        fs::remove_file(path).unwrap();
    }
}

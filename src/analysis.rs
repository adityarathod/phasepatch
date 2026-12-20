//! Bounded Rekordbox analysis decoding and asynchronous per-deck publication.
//!
//! File and tag lengths are validated before passing known sections to rekordcrate.
//! Optional sections are decoded independently so a damaged waveform cannot hide a grid.
use binrw::BinRead;
use notify::{RecursiveMode, Watcher};
use rekordcrate::anlz::{Content, Section};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const MAX_FILE_BYTES: usize = 32 * 1024 * 1024;
const MAX_COLUMNS: usize = 2_000_000;
const MAX_TAGS: usize = 10_000;
const MAX_ISSUES: usize = 8;
const CACHE_BYTES: usize = 96 * 1024 * 1024;
const CACHE_ENTRIES: usize = 32;
pub const DETAIL_COLUMNS_PER_SECOND: f64 = 150.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnalysisState {
    #[default]
    Unavailable,
    Loading,
    Partial,
    Ready,
    Stale,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WaveColumn {
    /// Amplitude on a 0–255 scale.
    pub height: u8,
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

#[derive(Debug, Clone, Default)]
pub struct Waveform {
    pub overview: Arc<[WaveColumn]>,
    pub detail: Arc<[WaveColumn]>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BeatMarker {
    pub time: f64,
    pub number: u16,
    pub bpm: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PhraseRegion {
    pub start: f64,
    pub end: f64,
    pub label: String,
    /// One-based beat number in the entire track (rather than beat within bar).
    pub beat: usize,
}

#[derive(Debug, Clone, PartialEq)]
struct PhraseMarker {
    beat: usize,
    label: String,
}

#[derive(Debug, Clone, Default)]
pub struct TrackAnalysis {
    pub grid: Arc<[BeatMarker]>,
    pub phrases: Arc<[PhraseRegion]>,
    pub mono: Waveform,
    pub rgb: Waveform,
    pub three_band: Waveform,
    pub duration: Option<f64>,
    pub issues: Vec<String>,
    phrase_markers: Arc<[PhraseMarker]>,
    phrase_end_beat: usize,
    damaged: bool,
}

impl TrackAnalysis {
    pub fn state(&self) -> AnalysisState {
        if !self.grid.is_empty()
            && !self.phrase_markers.is_empty()
            && self.duration.is_some()
            && !self.damaged
        {
            AnalysisState::Ready
        } else if !self.grid.is_empty()
            || !self.phrase_markers.is_empty()
            || [&self.mono, &self.rgb, &self.three_band]
                .iter()
                .any(|wave| !wave.detail.is_empty() || !wave.overview.is_empty())
        {
            AnalysisState::Partial
        } else {
            AnalysisState::Unavailable
        }
    }

    pub fn has_phrase_data(&self) -> bool {
        !self.phrase_markers.is_empty()
    }

    fn add_issue(&mut self, message: String) {
        if self.issues.len() < MAX_ISSUES {
            self.issues.push(message);
        }
    }

    fn byte_size(&self) -> usize {
        self.grid.len() * std::mem::size_of::<BeatMarker>()
            + self.phrases.len() * std::mem::size_of::<PhraseRegion>()
            + self.phrase_markers.len() * std::mem::size_of::<PhraseMarker>()
            + [&self.mono, &self.rgb, &self.three_band]
                .iter()
                .map(|wave| {
                    (wave.detail.len() + wave.overview.len()) * std::mem::size_of::<WaveColumn>()
                })
                .sum::<usize>()
    }

    /// Index into the actual grid, with an exact timestamp belonging to its own beat.
    pub fn beat_index(&self, time: f64) -> Option<usize> {
        if self.grid.is_empty() || !time.is_finite() {
            return None;
        }
        Some(
            self.grid
                .partition_point(|beat| beat.time <= time)
                .saturating_sub(1),
        )
    }

    /// Legacy beat phase is zero-based within a bar and continues beyond the last
    /// known beat; interpolate between grid markers, including variable tempo.
    pub fn beat_at(&self, time: f64) -> Option<(f32, f32, usize)> {
        let index = self.beat_index(time)?;
        let marker = self.grid[index];
        let period = self
            .grid
            .get(index + 1)
            .map(|next| next.time - marker.time)
            .unwrap_or_else(|| 60.0 / f64::from(marker.bpm));
        let phase = (time - marker.time) / period;
        Some((
            f32::from(marker.number - 1) + phase as f32,
            marker.bpm,
            index + 1,
        ))
    }

    pub fn phrase_at(&self, time: f64) -> Option<&PhraseRegion> {
        let index = self
            .phrases
            .partition_point(|phrase| phrase.start <= time)
            .checked_sub(1)?;
        let phrase = &self.phrases[index];
        (time < phrase.end).then_some(phrase)
    }

    pub fn phrases_at_beat(&self, beat: usize) -> (&str, &str, i32) {
        if self.phrase_markers.is_empty() {
            return ("", "", 0);
        }
        // Preserve the exporter's legacy first-phrase behavior before phrase start.
        let index = self
            .phrase_markers
            .partition_point(|phrase| phrase.beat <= beat)
            .saturating_sub(1);
        let label = &self.phrase_markers[index].label;
        let next = self.phrase_markers.get(index + 1);
        (
            label,
            next.map_or("", |phrase| phrase.label.as_str()),
            next.map_or(0, |phrase| phrase.beat as i32 - beat as i32),
        )
    }

    fn rebuild_regions(&mut self) {
        self.duration = [&self.mono, &self.rgb, &self.three_band]
            .iter()
            .map(|wave| wave.detail.len())
            .max()
            .filter(|count| *count > 0)
            .map(|count| count as f64 / DETAIL_COLUMNS_PER_SECOND);
        let time_for_beat = |beat: usize| {
            beat.checked_sub(1)
                .and_then(|index| self.grid.get(index))
                .map(|marker| marker.time)
        };
        self.phrases = self
            .phrase_markers
            .iter()
            .enumerate()
            .filter_map(|(index, marker)| {
                let start = time_for_beat(marker.beat)?;
                let end = self
                    .phrase_markers
                    .get(index + 1)
                    .and_then(|next| time_for_beat(next.beat))
                    .or_else(|| time_for_beat(self.phrase_end_beat))
                    .or(self.duration)
                    .or_else(|| {
                        self.grid
                            .last()
                            .map(|beat| beat.time + 60.0 / f64::from(beat.bpm))
                    })?;
                (end > start).then(|| PhraseRegion {
                    start,
                    end,
                    label: marker.label.clone(),
                    beat: marker.beat,
                })
            })
            .collect::<Vec<_>>()
            .into();
    }

    // Preserve missing fields during reanalysis of the same generation only.
    fn with_previous(&self, previous: &Self) -> Option<Self> {
        let mut result = self.clone();
        let mut stale = false;
        if result.grid.is_empty() && !previous.grid.is_empty() {
            result.grid = previous.grid.clone();
            stale = true;
        }
        if result.phrase_markers.is_empty() && !previous.phrase_markers.is_empty() {
            result.phrase_markers = previous.phrase_markers.clone();
            result.phrase_end_beat = previous.phrase_end_beat;
            stale = true;
        }
        for (wave, old_wave) in [
            (&mut result.mono, &previous.mono),
            (&mut result.rgb, &previous.rgb),
            (&mut result.three_band, &previous.three_band),
        ] {
            if wave.overview.is_empty() && !old_wave.overview.is_empty() {
                wave.overview = old_wave.overview.clone();
                stale = true;
            }
            if wave.detail.is_empty() && !old_wave.detail.is_empty() {
                wave.detail = old_wave.detail.clone();
                stale = true;
            }
        }
        if stale {
            result.rebuild_regions();
            Some(result)
        } else {
            None
        }
    }
}

fn be_u32(bytes: &[u8], offset: usize) -> Option<usize> {
    Some(u32::from_be_bytes(bytes.get(offset..offset + 4)?.try_into().ok()?) as usize)
}

fn scaled(value: u8, max: u16) -> u8 {
    ((u16::from(value) * 255 + max / 2) / max) as u8
}

fn rgb_column(bytes: &[u8]) -> WaveColumn {
    let raw = u16::from_be_bytes([bytes[0], bytes[1]]);
    WaveColumn {
        red: scaled(((raw >> 13) & 7) as u8, 7),
        green: scaled(((raw >> 10) & 7) as u8, 7),
        blue: scaled(((raw >> 7) & 7) as u8, 7),
        height: scaled(((raw >> 2) & 31) as u8, 31),
    }
}

fn mono_column(bytes: &[u8]) -> WaveColumn {
    WaveColumn {
        height: scaled(bytes[0] & 31, 31),
        red: 190,
        green: 190,
        blue: 190,
    }
}

fn preview_column(bytes: &[u8]) -> WaveColumn {
    // PWV4's last three bytes hold low, mid and high frequency energies.
    // The preceding byte describes energy below 10 kHz, not total energy.
    // These band magnitudes share the seven-bit amplitude scale of PWV6/7.
    normalized_band_column(&bytes[3..6])
}

fn normalized_band_column(bytes: &[u8]) -> WaveColumn {
    // PWV4 band magnitudes and PWV6/PWV7 entries use low, mid, high byte
    // order. Correlating raw entries against PWV5 RGB confirms this order.
    // Preserve relative heights with a common linear seven-bit-to-eight-bit
    // scale; the preview/detail tags can all contain values above 63.
    let low = scaled(bytes[0].min(127), 127);
    let mid = scaled(bytes[1].min(127), 127);
    let high = scaled(bytes[2].min(127), 127);
    WaveColumn {
        height: low.max(mid).max(high),
        red: low,
        green: mid,
        blue: high,
    }
}

fn waveform_entries(
    section: &[u8],
    header: usize,
    entry_size: usize,
    count: usize,
    decode: fn(&[u8]) -> WaveColumn,
) -> Option<Arc<[WaveColumn]>> {
    if count == 0
        || count > MAX_COLUMNS
        || count.checked_mul(entry_size)? != section.len().checked_sub(header)?
    {
        return None;
    }
    Some(
        section[header..]
            .chunks_exact(entry_size)
            .map(decode)
            .collect::<Vec<_>>()
            .into(),
    )
}

fn decode_tag(
    analysis: &mut TrackAnalysis,
    section: &[u8],
    header: usize,
    waveforms: bool,
) -> Option<()> {
    match &section[..4] {
        b"PQTZ" => {
            let count = be_u32(section, 20)?;
            if header != 24
                || count == 0
                || count > MAX_COLUMNS
                || count.checked_mul(8)? != section.len().checked_sub(header)?
            {
                return None;
            }
            let Content::BeatGrid(grid) = Section::read_be(&mut Cursor::new(section)).ok()?.content
            else {
                return None;
            };
            let markers: Vec<_> = grid
                .beats
                .into_iter()
                .map(|beat| BeatMarker {
                    time: f64::from(beat.time) / 1000.0,
                    number: beat.beat_number,
                    bpm: f32::from(beat.tempo) / 100.0,
                })
                .collect();
            if markers
                .iter()
                .any(|beat| !(1..=4).contains(&beat.number) || beat.bpm <= 0.0)
                || markers.windows(2).any(|pair| pair[0].time >= pair[1].time)
            {
                return None;
            }
            analysis.grid = markers.into();
        }
        b"PSSI" => {
            let count = u16::from_be_bytes(section.get(16..18)?.try_into().ok()?) as usize;
            if header != 32
                || be_u32(section, 12)? != 24
                || count == 0
                || count > 16_384
                || count.checked_mul(24)? != section.len().checked_sub(header)?
            {
                return None;
            }
            let Content::SongStructure(structure) =
                Section::read_be(&mut Cursor::new(section)).ok()?.content
            else {
                return None;
            };
            let parser = crate::utils::PhraseParser::new();
            let markers: Vec<_> = structure
                .data
                .phrases
                .iter()
                .map(|phrase| PhraseMarker {
                    beat: usize::from(phrase.beat),
                    label: parser.get_phrase_name(&structure.data.mood, phrase),
                })
                .collect();
            if markers.iter().any(|marker| marker.beat == 0)
                || markers.windows(2).any(|pair| pair[0].beat >= pair[1].beat)
            {
                return None;
            }
            analysis.phrase_markers = markers.into();
            analysis.phrase_end_beat = usize::from(structure.data.end_beat);
        }
        b"PWAV" if waveforms => {
            if header != 20 {
                return None;
            }
            analysis.mono.overview =
                waveform_entries(section, header, 1, be_u32(section, 12)?, mono_column)?;
        }
        b"PWV3" | b"PWV4" | b"PWV5" | b"PWV6" | b"PWV7" if waveforms => {
            let (size, expected_header, decoder, target): (
                usize,
                usize,
                fn(&[u8]) -> WaveColumn,
                &mut Arc<[WaveColumn]>,
            ) = match &section[..4] {
                b"PWV3" => (1, 24, mono_column, &mut analysis.mono.detail),
                b"PWV4" => (6, 24, preview_column, &mut analysis.rgb.overview),
                b"PWV5" => (2, 24, rgb_column, &mut analysis.rgb.detail),
                b"PWV6" => (
                    3,
                    20,
                    normalized_band_column,
                    &mut analysis.three_band.overview,
                ),
                _ => (
                    3,
                    24,
                    normalized_band_column,
                    &mut analysis.three_band.detail,
                ),
            };
            if header != expected_header || be_u32(section, 12)? != size {
                return None;
            }
            *target = waveform_entries(section, header, size, be_u32(section, 16)?, decoder)?;
        }
        _ => {}
    }
    Some(())
}

fn decode_file(analysis: &mut TrackAnalysis, bytes: &[u8], waveforms: bool) -> Option<()> {
    if bytes.get(..4)? != b"PMAI" {
        return None;
    }
    let mut offset = be_u32(bytes, 4)?;
    let mut tag_count = 0;
    let declared_length = be_u32(bytes, 8)?;
    if offset < 12 || offset > declared_length || offset > bytes.len() {
        return None;
    }
    let limit = declared_length.min(bytes.len());
    if declared_length != bytes.len() {
        analysis.damaged = true;
        analysis.add_issue(format!(
            "PMAI length {declared_length} differs from {} bytes read",
            bytes.len()
        ));
    }
    while offset < limit {
        tag_count += 1;
        if tag_count > MAX_TAGS {
            return None;
        }
        let remaining = bytes.get(offset..limit)?;
        let header = be_u32(remaining, 4)?;
        let size = be_u32(remaining, 8)?;
        if header < 12 || size < header || size > remaining.len() {
            return None;
        }
        if decode_tag(analysis, &remaining[..size], header, waveforms).is_none() {
            analysis.damaged = true;
            analysis.add_issue(format!(
                "Invalid {} analysis section",
                String::from_utf8_lossy(&remaining[..4])
            ));
        }
        offset += size;
    }
    Some(())
}

fn read_file(path: &Path) -> std::io::Result<Vec<u8>> {
    let file = File::open(path)?;
    if file.metadata()?.len() > MAX_FILE_BYTES as u64 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "analysis file exceeds size limit",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "analysis file exceeds size limit",
        ));
    }
    Ok(bytes)
}

fn normalized_base(path: &Path) -> PathBuf {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = parent
        .canonicalize()
        .unwrap_or_else(|_| parent.to_path_buf());
    parent.join(path.file_stem().unwrap_or_default())
}

fn sibling_paths(base: &Path) -> [PathBuf; 3] {
    let extensions = ["DAT", "EXT", "2EX"];
    let mut paths = extensions.map(|ext| {
        let mut path = base.as_os_str().to_os_string();
        path.push(".");
        path.push(ext);
        PathBuf::from(path)
    });
    if paths.iter().any(|path| !path.is_file()) {
        if let Some(entries) = base.parent().and_then(|parent| fs::read_dir(parent).ok()) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.file_stem() != base.file_name() {
                    continue;
                }
                let Some(ext) = path.extension().and_then(|extension| extension.to_str()) else {
                    continue;
                };
                if let Some(index) = extensions
                    .iter()
                    .position(|expected| ext.eq_ignore_ascii_case(expected))
                {
                    paths[index] = path;
                }
            }
        }
    }
    paths
}

fn load_paths(paths: &[PathBuf; 3], waveforms: bool) -> TrackAnalysis {
    let mut analysis = TrackAnalysis::default();
    let count = if waveforms { 3 } else { 2 };
    for path in &paths[..count] {
        match read_file(path) {
            Ok(bytes) => {
                if decode_file(&mut analysis, &bytes, waveforms).is_none() {
                    analysis.damaged = true;
                    analysis.add_issue(format!(
                        "{} has an invalid or incomplete ANLZ header",
                        path.display()
                    ));
                }
            }
            Err(error) => {
                // Older tracks legitimately have no .2EX, and streaming paths
                // may arrive late. Missing optional siblings are recoverable.
                if error.kind() != std::io::ErrorKind::NotFound || path == &paths[0] {
                    analysis.add_issue(format!("{}: {error}", path.display()));
                }
            }
        }
    }
    analysis.rebuild_regions();
    analysis
}

/// Synchronous loader for fixtures and diagnostics. The timing engine uses AnalysisLoader.
pub fn load_track_analysis(path: &Path) -> TrackAnalysis {
    load_paths(&sibling_paths(&normalized_base(path)), true)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalysisRequest {
    pub path: String,
    pub generation: u64,
    pub epoch: u64,
}

#[derive(Clone)]
pub struct AnalysisResult {
    pub request: AnalysisRequest,
    pub analysis: Arc<TrackAnalysis>,
    pub state: AnalysisState,
}

#[derive(Default)]
struct Mailbox {
    desired: [Option<AnalysisRequest>; 4],
    results: [Option<AnalysisResult>; 4],
    shutdown: bool,
}

/// Coalescing mailboxes keep both requested and completed work bounded to four
/// decks, even if track changes outpace the decoder.
pub struct AnalysisLoader {
    mailbox: Arc<Mutex<Mailbox>>,
    wake: mpsc::SyncSender<()>,
}

impl AnalysisLoader {
    pub fn new(waveforms: bool) -> Result<Self, String> {
        let mailbox = Arc::new(Mutex::new(Mailbox::default()));
        let worker_mailbox = mailbox.clone();
        let (wake, receiver) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("phasepatch-analysis".into())
            .spawn(move || analysis_worker(worker_mailbox, receiver, waveforms))
            .map_err(|error| format!("Could not start analysis worker: {error}"))?;
        Ok(Self { mailbox, wake })
    }

    pub fn set_requests(&self, desired: [Option<AnalysisRequest>; 4]) {
        let mut mailbox = self
            .mailbox
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if mailbox.desired != desired {
            mailbox.desired = desired;
            drop(mailbox);
            let _ = self.wake.try_send(());
        }
    }

    pub fn take_results(&self) -> [Option<AnalysisResult>; 4] {
        let mut mailbox = self
            .mailbox
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        std::mem::take(&mut mailbox.results)
    }
}

impl Drop for AnalysisLoader {
    fn drop(&mut self) {
        self.mailbox
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .shutdown = true;
        let _ = self.wake.try_send(());
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Signature {
    len: u64,
    modified: Option<SystemTime>,
    inode: u64,
}

fn signature(path: &Path) -> Option<Signature> {
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }
    Some(Signature {
        len: metadata.len(),
        modified: metadata.modified().ok(),
        inode: std::os::unix::fs::MetadataExt::ino(&metadata),
    })
}

struct Cached {
    signature: [Option<Signature>; 3],
    analysis: Arc<TrackAnalysis>,
    revision: u64,
    touched: Instant,
}

fn analysis_worker(mailbox: Arc<Mutex<Mailbox>>, wake: mpsc::Receiver<()>, waveforms: bool) {
    let mut cache: HashMap<PathBuf, Cached> = HashMap::new();
    let mut previous: [Option<(u64, AnalysisResult)>; 4] = Default::default();
    let mut revision = 0u64;
    let (watch_tx, watch_rx) = mpsc::sync_channel(32);
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let _ = watch_tx.try_send(event);
    })
    .ok();
    let mut watched = HashSet::new();
    loop {
        let (desired, shutdown) = {
            let mailbox = mailbox.lock().unwrap_or_else(|error| error.into_inner());
            (mailbox.desired.clone(), mailbox.shutdown)
        };
        if shutdown {
            break;
        }
        let bases = desired.each_ref().map(|request| {
            request
                .as_ref()
                .map(|request| normalized_base(Path::new(&request.path)))
        });
        let directories: HashSet<_> = bases
            .iter()
            .flatten()
            .filter_map(|path| path.parent().map(Path::to_path_buf))
            .collect();
        if let Some(watcher) = &mut watcher {
            for dir in watched.difference(&directories) {
                let _ = watcher.unwatch(dir);
            }
            watched.retain(|dir| directories.contains(dir));
            for dir in &directories {
                if !watched.contains(dir) && watcher.watch(dir, RecursiveMode::NonRecursive).is_ok()
                {
                    watched.insert(dir.clone());
                }
            }
        }

        let mut changed = HashSet::new();
        while let Ok(event) = watch_rx.try_recv() {
            if let Ok(event) = event {
                if matches!(
                    event.kind,
                    notify::EventKind::Modify(_)
                        | notify::EventKind::Create(_)
                        | notify::EventKind::Remove(_)
                ) {
                    changed.extend(event.paths.iter().map(|path| normalized_base(path)));
                }
            }
        }

        // At most four paths are inspected, with one load per shared path, per pass.
        let active: HashSet<_> = bases.iter().flatten().cloned().collect();
        for base in &active {
            let paths = sibling_paths(base);
            let signatures = paths.each_ref().map(|path| signature(path));
            let now = Instant::now();
            if let Some(entry) = cache.get_mut(base) {
                if entry.signature == signatures && !changed.contains(base) {
                    entry.touched = now;
                    continue;
                }
            }
            let analysis = Arc::new(load_paths(&paths, waveforms));
            revision = revision.wrapping_add(1);
            cache.insert(
                base.clone(),
                Cached {
                    signature: signatures,
                    analysis,
                    revision,
                    touched: now,
                },
            );
        }

        // Publish only the result matching the latest requested attachment and deck.
        let mut results = [None, None, None, None];
        let mut stale_results: HashMap<_, Arc<TrackAnalysis>> = HashMap::new();
        for index in 0..4 {
            let Some(request) = &desired[index] else {
                previous[index] = None;
                continue;
            };
            let Some(entry) = bases[index].as_ref().and_then(|base| cache.get(base)) else {
                continue;
            };
            let same_generation = previous[index]
                .as_ref()
                .filter(|(_, result)| &result.request == request);
            if same_generation.is_some_and(|(old_revision, _)| *old_revision == entry.revision) {
                continue;
            }
            let preserved = same_generation.and_then(|(_, last)| {
                let key = (entry.revision, Arc::as_ptr(&last.analysis));
                if let Some(shared) = stale_results.get(&key) {
                    return Some(shared.clone());
                }
                let merged = Arc::new(entry.analysis.with_previous(&last.analysis)?);
                stale_results.insert(key, merged.clone());
                Some(merged)
            });
            let (analysis, state) = match preserved {
                Some(analysis) => (analysis, AnalysisState::Stale),
                None => (entry.analysis.clone(), entry.analysis.state()),
            };
            let result = AnalysisResult {
                request: request.clone(),
                analysis,
                state,
            };
            previous[index] = Some((entry.revision, result.clone()));
            results[index] = Some(result);
        }
        {
            let mut mailbox = mailbox.lock().unwrap_or_else(|error| error.into_inner());
            for (index, result) in results.into_iter().enumerate() {
                if let Some(result) =
                    result.filter(|r| mailbox.desired[index].as_ref() == Some(&r.request))
                {
                    mailbox.results[index] = Some(result);
                }
            }
        }

        while cache.len() > CACHE_ENTRIES
            || cache
                .values()
                .map(|entry| entry.analysis.byte_size())
                .sum::<usize>()
                > CACHE_BYTES
        {
            let Some(path) = cache
                .iter()
                .filter(|(path, _)| !active.contains(*path))
                .min_by_key(|(_, entry)| entry.touched)
                .map(|(path, _)| path.clone())
            else {
                break;
            };
            cache.remove(&path);
        }
        // Polling also recovers absent parent directories, lost watch events, and
        // files that arrive late. File contents are decoded only on a new revision.
        match wake.recv_timeout(Duration::from_millis(500)) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const FIXTURE_DIRS: [&str; 2] = ["P016/0000875E", "P053/0001D21F"];

    pub(crate) fn fixtures() -> [PathBuf; 2] {
        let cargo_home = std::env::var_os("CARGO_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").expect("cargo home")).join(".cargo")
            });
        let checkout = fs::read_dir(cargo_home.join("git/checkouts"))
            .expect("cargo git checkouts")
            .flatten()
            .find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("rekordcrate-")
            })
            .expect("pinned rekordcrate checkout");
        let root = checkout
            .path()
            .join("a540c4f/data/complete_export/demo_tracks/PIONEER/USBANLZ");
        FIXTURE_DIRS.map(|directory| root.join(directory).join("ANLZ0000.DAT"))
    }

    #[test]
    fn decode_both_rekordcrate_fixtures() {
        let expected = [
            (25866, 368, 19, "Chorus", 128.0),
            (19208, 257, 11, "Intro", 120.0),
        ];
        for (path, (columns, beats, phrases, first_phrase, bpm)) in fixtures().iter().zip(expected)
        {
            let analysis = load_track_analysis(path);
            assert_eq!(analysis.state(), AnalysisState::Ready, "{path:?}");
            assert_eq!(analysis.grid.len(), beats);
            assert!((analysis.grid[0].bpm - bpm).abs() < 0.01);
            assert_eq!(analysis.grid[0].time, 0.025);
            assert_eq!(analysis.phrases.len(), phrases);
            assert_eq!(analysis.phrases[0].label, first_phrase);
            assert_eq!(analysis.phrases[0].start, analysis.grid[0].time);
            assert_eq!(
                analysis.phrases[1].start,
                analysis.grid[analysis.phrases[1].beat - 1].time
            );
            assert_eq!(
                analysis.phrase_at(analysis.phrases[1].start).unwrap(),
                &analysis.phrases[1]
            );
            assert_eq!(analysis.rgb.detail.len(), columns);
            assert_eq!(analysis.three_band.detail.len(), columns);
            assert_eq!(analysis.mono.detail.len(), columns);
            assert_eq!(analysis.mono.overview.len(), 400);
            assert_eq!(analysis.rgb.overview.len(), 1200);
            assert_eq!(analysis.three_band.overview.len(), 1200);
            assert_eq!(analysis.duration, Some(columns as f64 / 150.0));
        }
    }

    #[test]
    fn exact_rgb_packing_and_three_band_order() {
        let raw = ((7u16 << 13) | (2 << 10) | (5 << 7) | (17 << 2) | 3).to_be_bytes();
        assert_eq!(
            rgb_column(&raw),
            WaveColumn {
                height: 140,
                red: 255,
                green: 73,
                blue: 182,
            }
        );
        let sample = normalized_band_column(&[127, 0, 63]);
        assert_eq!(
            sample,
            WaveColumn {
                height: 255,
                red: 255,
                green: 0,
                blue: 126
            }
        );
        // Preview values above 63 remain distinct and are never clipped
        // to the former, incorrectly assumed six-bit range.
        assert_eq!(
            normalized_band_column(&[80, 100, 127]),
            WaveColumn {
                height: 255,
                red: 161,
                green: 201,
                blue: 255,
            }
        );
        let fixtures = fixtures();
        let first = load_track_analysis(&fixtures[0]);
        assert_eq!(
            first.rgb.detail[0],
            WaveColumn {
                height: 0,
                red: 255,
                green: 255,
                blue: 255
            }
        );
        let second = load_track_analysis(&fixtures[1]);
        assert_eq!(second.rgb.detail[0], rgb_column(&[0x4b, 0x80]));
        assert_eq!(
            second.three_band.detail[3],
            WaveColumn {
                height: 173,
                red: 32,
                green: 173,
                blue: 68
            }
        );
        assert_eq!(
            first.three_band.overview[0],
            WaveColumn {
                height: 36,
                red: 36,
                green: 30,
                blue: 6,
            }
        );
        assert_eq!(
            second.three_band.overview[0],
            WaveColumn {
                height: 38,
                red: 38,
                green: 18,
                blue: 8,
            }
        );
    }

    #[test]
    fn rgb_preview_preserves_seven_bit_band_magnitudes() {
        // Ignore unknown prefix bytes and the bottom-half-spectrum byte.
        assert_eq!(
            preview_column(&[0xff, 0xee, 0xdd, 64, 32, 16]),
            WaveColumn {
                height: 129,
                red: 129,
                green: 64,
                blue: 32,
            }
        );
        assert_eq!(
            preview_column(&[0, 0, 255, 0, 0, 127]),
            WaveColumn {
                height: 255,
                red: 0,
                green: 0,
                blue: 255,
            }
        );
        let paths = fixtures();
        let first = load_track_analysis(&paths[0]);
        let second = load_track_analysis(&paths[1]);
        assert_eq!(
            first.rgb.overview[0],
            WaveColumn {
                height: 169,
                red: 169,
                green: 129,
                blue: 6,
            }
        );
        assert_eq!(
            second.rgb.overview[0],
            WaveColumn {
                height: 90,
                red: 90,
                green: 56,
                blue: 22,
            }
        );
    }

    #[test]
    fn variable_grid_exact_boundary_and_interpolation() {
        let mut analysis = TrackAnalysis::default();
        analysis.grid = vec![
            BeatMarker {
                time: 0.1,
                number: 1,
                bpm: 120.0,
            },
            BeatMarker {
                time: 0.7,
                number: 2,
                bpm: 90.0,
            },
            BeatMarker {
                time: 1.2,
                number: 3,
                bpm: 120.0,
            },
        ]
        .into();
        assert_eq!(analysis.beat_at(0.4), Some((0.5, 120.0, 1)));
        assert_eq!(analysis.beat_at(0.7), Some((1.0, 90.0, 2)));
        assert_eq!(analysis.beat_at(1.2), Some((2.0, 120.0, 3)));
        assert_eq!(analysis.beat_at(1.45), Some((2.5, 120.0, 3)));
    }

    #[test]
    fn corrupt_waveform_does_not_hide_valid_phrase_or_grid() {
        let dat = fixtures()[0].clone();
        let ext = dat.with_extension("EXT");
        let mut ext_bytes = fs::read(&ext).unwrap();
        let mut offset = be_u32(&ext_bytes, 4).unwrap();
        while offset < ext_bytes.len() {
            let length = be_u32(&ext_bytes, offset + 8).unwrap();
            if &ext_bytes[offset..offset + 4] == b"PWV5" {
                ext_bytes[offset + 16..offset + 20].copy_from_slice(&u32::MAX.to_be_bytes());
                break;
            }
            offset += length;
        }
        let mut analysis = TrackAnalysis::default();
        decode_file(&mut analysis, &fs::read(dat).unwrap(), true).unwrap();
        decode_file(&mut analysis, &ext_bytes, true).unwrap();
        analysis.rebuild_regions();
        assert_eq!(analysis.state(), AnalysisState::Partial);
        assert!(analysis.rgb.detail.is_empty());
        assert_eq!(analysis.mono.detail.len(), 25866);
        assert_eq!(analysis.grid.len(), 368);
        assert_eq!(analysis.phrases.len(), 19);
        for end in 0..32 {
            let mut truncated = TrackAnalysis::default();
            let _ = decode_file(&mut truncated, &ext_bytes[..end], true);
        }
    }

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "phasepatch-analysis-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn wait_results(
        loader: &AnalysisLoader,
        predicate: impl Fn(&AnalysisResult) -> bool,
    ) -> [Option<AnalysisResult>; 4] {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut found: [Option<AnalysisResult>; 4] = Default::default();
        while Instant::now() < deadline {
            for (index, result) in loader.take_results().into_iter().enumerate() {
                if let Some(result) = result.filter(&predicate) {
                    found[index] = Some(result);
                }
            }
            if found[0].is_some() && found[1].is_some() {
                return found;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out waiting for both deck analysis results");
    }

    #[test]
    fn loader_shares_tracks_and_recovers_late_siblings_and_generations() {
        let dir = TempDir::new();
        let source = fixtures()[0].clone();
        let path = dir.0.join("音楽.dat");
        let loader = AnalysisLoader::new(true).unwrap();
        let request = AnalysisRequest {
            path: path.to_string_lossy().into(),
            generation: 1,
            epoch: 1,
        };
        let requests = [Some(request.clone()), Some(request.clone()), None, None];
        loader.set_requests(requests.clone());
        let missing = wait_results(&loader, |result| result.state == AnalysisState::Unavailable);
        assert!(Arc::ptr_eq(
            &missing[0].as_ref().unwrap().analysis,
            &missing[1].as_ref().unwrap().analysis
        ));

        fs::copy(&source, &path).unwrap();
        let partial = wait_results(&loader, |result| !result.analysis.grid.is_empty());
        assert_eq!(partial[0].as_ref().unwrap().analysis.grid.len(), 368);
        assert_eq!(partial[0].as_ref().unwrap().state, AnalysisState::Partial);

        fs::copy(source.with_extension("EXT"), path.with_extension("ext")).unwrap();
        fs::copy(source.with_extension("2EX"), path.with_extension("2ex")).unwrap();
        let ready = wait_results(&loader, |result| {
            result.state == AnalysisState::Ready && !result.analysis.three_band.detail.is_empty()
        });
        assert!(Arc::ptr_eq(
            &ready[0].as_ref().unwrap().analysis,
            &ready[1].as_ref().unwrap().analysis
        ));

        // A truncated replacement retains prior valid data only for that generation.
        fs::write(path.with_extension("ext"), b"PMAI").unwrap();
        let stale = wait_results(&loader, |result| result.state == AnalysisState::Stale);
        assert!(Arc::ptr_eq(
            &stale[0].as_ref().unwrap().analysis,
            &stale[1].as_ref().unwrap().analysis
        ));
        assert_eq!(stale[0].as_ref().unwrap().analysis.rgb.detail.len(), 25866);
        let replacement = AnalysisRequest {
            generation: 2,
            epoch: 2,
            ..request
        };
        loader.set_requests([
            Some(replacement.clone()),
            Some(replacement.clone()),
            None,
            None,
        ]);
        let new_generation = wait_results(&loader, |result| result.request == replacement);
        assert!(new_generation[0]
            .as_ref()
            .unwrap()
            .analysis
            .rgb
            .detail
            .is_empty());
        assert_ne!(
            new_generation[0].as_ref().unwrap().state,
            AnalysisState::Stale
        );
    }
}

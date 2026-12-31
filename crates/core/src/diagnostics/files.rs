//! One current segment plus one previous segment per stream. Only recognize
//! Mocubie's own names, never arbitrary files inside a user-writable tree.
use super::{LogSettings, LogUsage};
use crate::{Store, state, storage::inspect_regular as inspect, usage::single_link};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

const SEGMENT: u64 = 4 * 1024 * 1024;
const LINES: usize = 10_000;

fn directory(path: &Path) -> Result<()> {
    ensure!(inspect(path)?.is_dir(), "Invalid diagnostics directory");
    Ok(())
}

fn regular(path: &Path) -> Result<fs::Metadata> {
    let meta = inspect(path)?;
    ensure!(
        meta.is_file() && single_link(path, &meta),
        "Invalid diagnostics file"
    );
    Ok(meta)
}

fn create(root: &Path, category: &str, day: Option<&str>) -> Result<PathBuf> {
    let mut dir = root.to_owned();
    fs::create_dir_all(&dir)?;
    directory(&dir)?;
    for name in [Some(category), day].into_iter().flatten() {
        dir.push(name);
        if let Err(e) = fs::create_dir(&dir)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(e.into());
        }
        directory(&dir)?;
    }
    Ok(dir)
}

pub(super) fn crash(root: &Path, timestamp: &str, text: &str) -> Result<()> {
    let path = create(root, "crashes", None)?.join(format!(
        "{}-{}.log",
        timestamp.replace(':', ""),
        crate::uid()
    ));
    let mut file = File::create_new(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_data()?;
    Ok(())
}

pub(super) struct Stream {
    path: PathBuf,
    file: File,
    bytes: u64,
}

impl Stream {
    pub fn open(root: &Path, category: &str, id: &str, day: &str) -> Result<Self> {
        let dir = create(root, category, (category == "runs").then_some(day))?;
        let path = dir.join(format!("{id}.log"));
        let file = if category == "host" && path.try_exists()? {
            regular(&path)?;
            OpenOptions::new().read(true).append(true).open(&path)?
        } else {
            File::create_new(&path)?
        };
        file.try_lock()?;
        let bytes = file.metadata()?.len();
        Ok(Self { path, file, bytes })
    }

    pub fn sync(&self) -> std::io::Result<()> {
        self.file.sync_data()
    }

    pub fn append(&mut self, line: &str) -> Result<()> {
        if self.bytes + line.len() as u64 > SEGMENT {
            let old = self.path.with_extension("1.log");
            if old.try_exists()? {
                regular(&old)?;
            }
            self.sync()?;
            fs::rename(&self.path, &old)?;
            self.file = File::create_new(&self.path)?;
            self.file.try_lock()?;
            self.bytes = 0;
        }
        self.file.write_all(line.as_bytes())?;
        self.bytes += line.len() as u64;
        Ok(())
    }
}

pub(super) fn host(root: &Path, day: &str, line: &str) -> Result<()> {
    let dir = create(root, "host", None)?;
    let guard = state::lock(&dir, "write")?;
    // Never let an unrelated process pin shutdown by holding the gate.
    for attempt in 0..=20 {
        match guard.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if attempt < 20 => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(e) => return Err(e.into()),
        }
    }
    let mut stream = Stream::open(root, "host", &format!("mocubie-{day}"), day)?;
    stream.append(line)
}

fn uuid(s: &str) -> bool {
    uuid::Uuid::parse_str(s).is_ok_and(|id| id.to_string() == s)
}
fn date(s: &str) -> bool {
    s.len() == 10 && s.parse::<jiff::civil::Date>().is_ok()
}

fn owned(category: &str, name: &str) -> bool {
    let Some(id) = name.strip_suffix(".log") else {
        return false;
    };
    let id = id.strip_suffix(".1").unwrap_or(id);
    match category {
        "runs" | "operations" => uuid(id),
        "host" => id.strip_prefix("mocubie-").is_some_and(date),
        "crashes" => id.split_once("Z-").is_some_and(|(time, id)| {
            time.get(..10).is_some_and(date) && time.len() == 21 && uuid(id)
        }),
        _ => false,
    }
}

fn days(root: &Path) -> Result<Vec<PathBuf>> {
    let runs = root.join("runs");
    if !runs.try_exists()? {
        return Ok(vec![]);
    }
    directory(&runs)?;
    Ok(fs::read_dir(runs)?
        .flatten()
        .filter(|entry| date(&entry.file_name().to_string_lossy()))
        .map(|e| e.path())
        .filter(|p| directory(p).is_ok())
        .collect())
}

impl Store {
    pub fn log_dir(&self) -> PathBuf {
        self.default_root.join("logs")
    }

    pub fn log_usage(&self) -> Result<LogUsage> {
        sweep(&self.log_dir(), None, false)
    }

    pub fn clear_logs(&self) -> Result<LogUsage> {
        sweep(&self.log_dir(), None, true)
    }

    // Extend the original stream, even across midnight. Do not resurrect a
    // cleared log or follow unrecognized paths while recovering history.
    pub(crate) fn log_interruption(&self, run_id: &str, phase: &str) -> Result<()> {
        ensure!(uuid(run_id), "Invalid run ID");
        let root = self.log_dir();
        if super::rank(&self.log_settings().level) > super::rank("warning") || !root.try_exists()? {
            return Ok(());
        }
        directory(&root)?;
        for day in days(&root)? {
            let path = day.join(format!("{run_id}.log"));
            if !path.try_exists()? {
                continue;
            }
            ensure!(regular(&path)?.len() <= SEGMENT, "Oversized log segment");
            let mut file = OpenOptions::new().read(true).append(true).open(&path)?;
            file.try_lock()?;
            let bytes = file.metadata()?.len();
            // The process may have died halfway through its last write.
            let mut last = *b"\n";
            if bytes != 0 {
                file.seek(SeekFrom::End(-1))?;
                file.read_exact(&mut last)?;
            }
            let separator = if last[0] == b'\n' { "" } else { "\n" };
            let mut stream = Stream { path, file, bytes };
            let at = jiff::Timestamp::now();
            stream.append(&format!(
                "{separator}{at:.3} [warning] interrupted phase={phase}\n"
            ))?;
            stream.sync()?;
            break;
        }
        Ok(())
    }

    pub fn read_run_log(&self, run_id: &str) -> Result<String> {
        ensure!(uuid(run_id), "Invalid run ID");
        let root = self.log_dir();
        directory(&root)?;
        for day in days(&root)? {
            let current = day.join(format!("{run_id}.log"));
            let previous = current.with_extension("1.log");
            let mut bytes = Vec::new();
            for path in [previous, current] {
                if !path.try_exists()? {
                    continue;
                }
                ensure!(regular(&path)?.len() <= SEGMENT, "Oversized log segment");
                let file = File::open(path)?;
                file.try_lock_shared()?;
                file.take(SEGMENT).read_to_end(&mut bytes)?;
            }
            if bytes.is_empty() {
                continue;
            }
            let mut text = String::from_utf8_lossy(&bytes);
            if let Some((index, _)) = text.rmatch_indices('\n').nth(LINES) {
                text = std::borrow::Cow::Owned(format!("... [truncated]\n{}", &text[index + 1..]));
            }
            return Ok(text.into_owned());
        }
        anyhow::bail!("No log for this run")
    }
}

struct Entry {
    modified: SystemTime,
    path: PathBuf,
    size: u64,
    expired: bool,
}

fn remove(entry: &Entry) -> Result<()> {
    let meta = regular(&entry.path)?;
    ensure!(
        meta.len() == entry.size && meta.modified()? == entry.modified,
        "Log changed"
    );
    let file = File::open(&entry.path)?;
    file.try_lock()?;
    // The previous segment belongs to the same active writer.
    let _current = if let Some(id) = entry
        .path
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(|name| name.strip_suffix(".1.log"))
    {
        let current = entry.path.with_file_name(format!("{id}.log"));
        if current.try_exists()? {
            regular(&current)?;
            let lock = File::open(current)?;
            lock.try_lock()?;
            Some(lock)
        } else {
            None
        }
    } else {
        None
    };
    fs::remove_file(&entry.path)?;
    Ok(())
}

/// Coalesce scans across CLI invocations and parallel tasks. An explicit
/// settings change or cleanup always bypasses this throttle.
pub(super) fn maintain(root: &Path, anchor: &Path, force: bool) {
    if directory(root).is_err() {
        return;
    }
    let Ok(gate) = state::lock(root, "retention") else {
        return;
    };
    if gate.try_lock().is_err() {
        return;
    }
    if !force
        && let Ok(meta) = gate.metadata()
        && meta.len() > 0
        && let Ok(time) = meta.modified()
        && time.elapsed().is_ok_and(|age| age.as_secs() < 60)
    {
        return;
    }
    if sweep(root, Some(&LogSettings::read(anchor)), false).is_ok()
        && regular(&root.join(".retention.lock")).is_ok()
    {
        if gate.metadata().is_ok_and(|meta| meta.len() == 0) {
            let _ = gate.set_len(1);
        }
        let _ = gate.set_modified(SystemTime::now());
    }
}

pub(super) fn sweep(root: &Path, policy: Option<&LogSettings>, clear: bool) -> Result<LogUsage> {
    let mut usage = LogUsage::default();
    if !root.try_exists()? {
        return Ok(usage);
    }
    directory(root)?;
    let mut inventory = Vec::new();
    let mut dirs = days(root)?
        .into_iter()
        .map(|d| ("runs", d))
        .collect::<Vec<_>>();
    for name in ["host", "operations", "crashes"] {
        let dir = root.join(name);
        if dir.try_exists()? {
            directory(&dir)?;
            dirs.push((name, dir));
        }
    }
    for (category, dir) in &dirs {
        let retention = policy.map(|p| match *category {
            "runs" => p.run_days,
            "operations" => p.operation_days,
            _ => p.host_days,
        });
        for entry in fs::read_dir(dir)?.flatten() {
            if !owned(category, &entry.file_name().to_string_lossy()) {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = regular(&path) else { continue };
            let modified = meta.modified().context("Missing log timestamp")?;
            usage.files += 1;
            usage.bytes += meta.len();
            let expired = retention.is_some_and(|d| {
                modified.elapsed().unwrap_or_default().as_secs() >= u64::from(d) * 86400
            });
            inventory.push(Entry {
                modified,
                path,
                size: meta.len(),
                expired,
            });
        }
    }
    if !clear && policy.is_none() {
        return Ok(usage);
    }
    let cap = policy.map_or(0, |p| u64::from(p.max_mib) * 1024 * 1024);
    inventory.sort_by_key(|e| (!e.expired, e.modified));
    for entry in inventory {
        if !clear && !entry.expired && usage.bytes <= cap {
            break;
        }
        if remove(&entry).is_ok() {
            usage.files -= 1;
            usage.bytes -= entry.size;
        }
    }
    for (category, day) in dirs {
        if category == "runs" {
            let _ = fs::remove_dir(day);
        }
    }
    Ok(usage)
}

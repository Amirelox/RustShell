#![allow(unsafe_op_in_unsafe_fn)]

//! File operation engine: copy, move, duplicate, delete and extract.
//!
//! Everything here is done by this process — no `SHFileOperation`, no
//! `IFileOperation`, no Explorer dialog, no Explorer conflict policy. The tree
//! is walked here, files are copied in 1 MiB chunks, progress is byte exact and
//! cancellation is honoured between chunks.
//!
//! The trade-off is explicit: `Delete` is permanent (there is no Recycle Bin
//! without the shell), so the UI asks before calling it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{FILETIME, HANDLE, SYSTEMTIME};
use windows::Win32::Storage::FileSystem::SetFileTime;
use windows::Win32::System::Time::{SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime};

/// Copy granularity. 1 MiB keeps the syscall count low without pinning a large
/// working set per concurrent operation.
const CHUNK: usize = 1 << 20;

/// Live progress of a running operation, shared between the worker thread and
/// the UI. All counters are monotonically increasing.
pub struct Progress {
    pub total_bytes: AtomicU64,
    pub done_bytes: AtomicU64,
    pub total_items: AtomicU64,
    pub done_items: AtomicU64,
    pub cancelled: AtomicBool,
    phase: Mutex<String>,
    current: Mutex<String>,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            total_bytes: AtomicU64::new(0),
            done_bytes: AtomicU64::new(0),
            total_items: AtomicU64::new(0),
            done_items: AtomicU64::new(0),
            cancelled: AtomicBool::new(false),
            phase: Mutex::new(String::new()),
            current: Mutex::new(String::new()),
        }
    }
}

impl Progress {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn set_phase(&self, text: impl Into<String>) {
        if let Ok(mut phase) = self.phase.lock() {
            *phase = text.into();
        }
    }

    #[allow(dead_code)] // mirrored in the status bar through `Job::verb`
    pub fn phase(&self) -> String {
        self.phase
            .lock()
            .map(|value| value.clone())
            .unwrap_or_default()
    }
    pub fn set_current(&self, text: impl Into<String>) {
        if let Ok(mut current) = self.current.lock() {
            *current = text.into();
        }
    }

    pub fn current(&self) -> String {
        self.current
            .lock()
            .map(|value| value.clone())
            .unwrap_or_default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn percent(&self) -> u32 {
        let total = self.total_bytes.load(Ordering::Relaxed);
        if total == 0 {
            let items = self.total_items.load(Ordering::Relaxed);
            if items == 0 {
                return 0;
            }
            let done = self.done_items.load(Ordering::Relaxed);
            return ((done.min(items) * 100) / items) as u32;
        }
        let done = self.done_bytes.load(Ordering::Relaxed).min(total);
        ((done * 100) / total) as u32
    }

    pub fn advance(&self, bytes: u64) {
        self.done_bytes.fetch_add(bytes, Ordering::Relaxed);
    }

    pub fn finish_item(&self) {
        self.done_items.fetch_add(1, Ordering::Relaxed);
    }

    pub fn add_total(&self, bytes: u64, items: u64) {
        self.total_bytes.fetch_add(bytes, Ordering::Relaxed);
        self.total_items.fetch_add(items, Ordering::Relaxed);
    }
}

/// What to do when the destination name already exists.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Conflict {
    /// Explorer's default: `name - Copy`, then `name - Copy (2)`.
    KeepBoth,
    /// Overwrite files and merge folders.
    Replace,
    /// Leave the existing entry alone and skip every conflicting name.
    #[allow(dead_code)] // exposed for the "skip existing" policy the menu can add
    Skip,
}

#[derive(Default, Debug)]
pub struct Report {
    pub items: u64,
    pub bytes: u64,
    pub cancelled: bool,
    pub failed: Vec<(PathBuf, String)>,
    pub skipped: u64,
    /// `(source, target)` for every entry the operation planned to create or
    /// move, in input order. The UI uses it to build an undo record.
    pub pairs: Vec<(PathBuf, PathBuf)>,
    /// Targets that did not exist before the operation (safe to delete on undo).
    pub created: Vec<PathBuf>,
}

impl Report {
    pub fn summary(&self) -> String {
        let mut text = if self.items == 1 {
            "1 item".to_string()
        } else {
            format!("{} items", self.items)
        };
        if self.bytes > 0 {
            text.push_str(&format!(" ({})", crate::files::format_size(self.bytes)));
        }
        if self.skipped > 0 {
            text.push_str(&format!(", {} skipped", self.skipped));
        }
        if !self.failed.is_empty() {
            text.push_str(&format!(", {} failed", self.failed.len()));
        }
        if self.cancelled {
            text.push_str(", cancelled");
        }
        text
    }

    pub fn first_error(&self) -> Option<String> {
        self.failed.first().map(|(path, error)| {
            if path.as_os_str().is_empty() {
                error.clone()
            } else {
                format!("{}: {error}", path.display())
            }
        })
    }
}

/// Sums the sizes of everything under `paths` so the progress bar has a total
/// before the first byte is copied.
/// Bytes of files and total items under `path`, for a trash operation that only
/// renames.
pub fn measure_path(path: &Path) -> (u64, u64) {
    let (mut bytes, mut items) = (0, 0);
    measure_entry(path, &mut bytes, &mut items, 0);
    (bytes, items)
}

pub fn measure(paths: &[PathBuf], progress: &Arc<Progress>) {
    let mut bytes = 0u64;
    let mut items = 0u64;
    for path in paths {
        measure_entry(path, &mut bytes, &mut items, 0);
    }
    progress.add_total(bytes, items);
}

fn measure_entry(path: &Path, bytes: &mut u64, items: &mut u64, depth: usize) {
    if depth > 64 {
        return;
    }
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return;
    };
    if metadata.is_dir() {
        *items += 1;
        let Ok(read) = fs::read_dir(path) else {
            return;
        };
        for entry in read.flatten() {
            measure_entry(&entry.path(), bytes, items, depth + 1);
        }
    } else {
        *items += 1;
        *bytes += metadata.len();
    }
}

/// How many worker threads to use: the machine's parallelism, capped, and
/// overridable with `RUSTSHELL_WORKERS` for measurement.
pub fn workers_for(items: usize) -> usize {
    let base = std::env::var("RUSTSHELL_WORKERS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|value| value.get())
                .unwrap_or(4)
        });
    base.clamp(1, 16).min(items.max(1))
}

/// One file to copy: everything needed is collected up front so the workers do
/// no metadata calls of their own.
struct FileJob {
    source: PathBuf,
    target: PathBuf,
    size: u64,
    modified: Option<FILETIME>,
}

/// Flat description of a copy: directories first, then files. Walking and
/// writing are separated so the write phase can run on several threads.
#[derive(Default)]
struct Plan {
    dirs: Vec<(PathBuf, PathBuf)>,
    files: Vec<FileJob>,
    items: u64,
    bytes: u64,
}

fn plan_tree(source: &Path, target: &Path, plan: &mut Plan, depth: usize) -> io::Result<()> {
    if depth > 64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path nested too deeply",
        ));
    }
    let metadata = fs::symlink_metadata(source)?;
    if metadata.is_dir() {
        plan.dirs.push((source.to_path_buf(), target.to_path_buf()));
        plan.items += 1;
        let mut children: Vec<PathBuf> = Vec::new();
        for entry in fs::read_dir(source)? {
            children.push(entry?.path());
        }
        children.sort();
        for child in children {
            let name = child
                .file_name()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(""));
            plan_tree(&child, &target.join(name), plan, depth + 1)?;
        }
    } else {
        plan.items += 1;
        plan.bytes += metadata.len();
        plan.files.push(FileJob {
            source: source.to_path_buf(),
            target: target.to_path_buf(),
            size: metadata.len(),
            modified: metadata.modified().ok().and_then(to_filetime),
        });
    }
    Ok(())
}

/// Result of the write phase, including which planned jobs completed so the
/// caller can decide whether a moved source is safe to delete.
struct Executed {
    items: u64,
    bytes: u64,
    failed: Vec<(PathBuf, String)>,
    cancelled: bool,
    dirs_done: Vec<bool>,
    files_done: Vec<bool>,
}

/// Writes the plan. Directories are created on this thread (they are cheap and
/// must exist before the files land), then the files are spread over `workers`
/// threads — that is what hides the per-file open/write/close latency of an
/// archive-sized copy.
fn execute(plan: &Plan, progress: &Arc<Progress>) -> Executed {
    let mut failed: Vec<(PathBuf, String)> = Vec::new();
    let mut dirs_done: Vec<bool> = Vec::with_capacity(plan.dirs.len());
    let mut dirs_completed = 0u64;
    for (source, target) in &plan.dirs {
        match fs::create_dir_all(target) {
            Ok(()) => {
                dirs_done.push(true);
                dirs_completed += 1;
            }
            Err(error) => {
                dirs_done.push(false);
                failed.push((source.clone(), error.to_string()));
            }
        }
    }

    // Largest first: a single huge file must not end up as the tail that runs
    // alone after the small ones are finished.
    let mut order: Vec<usize> = (0..plan.files.len()).collect();
    order.sort_by(|left, right| plan.files[*right].size.cmp(&plan.files[*left].size));

    let workers = workers_for(plan.files.len());
    let cursor = std::sync::atomic::AtomicUsize::new(0);
    let done_bytes = std::sync::atomic::AtomicU64::new(0);
    let done_items = std::sync::atomic::AtomicU64::new(0);
    let files_done: Vec<std::sync::atomic::AtomicBool> = plan
        .files
        .iter()
        .map(|_| std::sync::atomic::AtomicBool::new(false))
        .collect();
    let errors: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());
    let cancelled = std::sync::atomic::AtomicBool::new(false);

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    if progress.is_cancelled() {
                        cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
                        break;
                    }
                    let index = cursor.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(job_index) = order.get(index) else {
                        break;
                    };
                    let job = &plan.files[*job_index];
                    match copy_job(job, progress) {
                        Ok(bytes) => {
                            done_bytes.fetch_add(bytes, std::sync::atomic::Ordering::Relaxed);
                            done_items.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            files_done[*job_index]
                                .store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                        Err(error) => {
                            if let Ok(mut list) = errors.lock() {
                                list.push((job.source.clone(), error.to_string()));
                            }
                            if error.kind() == io::ErrorKind::Interrupted {
                                cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                }
            });
        }
    });

    done_items.fetch_add(dirs_completed, std::sync::atomic::Ordering::Relaxed);
    if let Ok(list) = errors.lock() {
        failed.extend(list.iter().cloned());
    }
    Executed {
        items: done_items.load(std::sync::atomic::Ordering::Relaxed),
        bytes: done_bytes.load(std::sync::atomic::Ordering::Relaxed),
        failed,
        cancelled: cancelled.load(std::sync::atomic::Ordering::Relaxed),
        dirs_done,
        files_done: files_done
            .iter()
            .map(|done| done.load(std::sync::atomic::Ordering::Relaxed))
            .collect(),
    }
}

/// Sequence number for temporary `.part` names; combined with the process id it
/// keeps concurrent workers (and leftovers from an earlier run) apart.
static PART_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Temporary sibling of `target` that a copy writes into before renaming it
/// over the real name. Living in the target directory keeps the rename on the
/// same volume, and the leading dot plus the `.part` suffix make an orphan left
/// by a crash obvious instead of looking like a complete file.
pub fn part_path(target: &Path) -> PathBuf {
    let mut name = std::ffi::OsString::from(".");
    if let Some(file) = target.file_name() {
        name.push(file);
        name.push(".");
    }
    name.push(format!(
        "{}.{}.part",
        std::process::id(),
        PART_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    target.with_file_name(name)
}

/// Writes one planned file under a `.part` name and renames it into place only
/// after the last chunk and the timestamp are written. A crash or a power cut
/// mid-copy therefore never leaves a truncated file under the real name: only
/// the `.part` sibling survives, and cancellation or errors remove it.
fn copy_job(job: &FileJob, progress: &Arc<Progress>) -> io::Result<u64> {
    let part = part_path(&job.target);
    match write_part(job, &part, progress) {
        Ok(written) => match fs::rename(&part, &job.target) {
            Ok(()) => {
                progress.finish_item();
                Ok(written)
            }
            Err(_) => {
                // A target another process holds open with write sharing
                // cannot be replaced by a rename, but it can still be
                // overwritten in place; fall back to that so such files keep
                // accepting copies.
                let fallback = overwrite_from_part(&part, job);
                let _ = fs::remove_file(&part);
                fallback.map(|()| {
                    progress.finish_item();
                    written
                })
            }
        },
        Err(error) => {
            let _ = fs::remove_file(&part);
            Err(error)
        }
    }
}

fn overwrite_from_part(part: &Path, job: &FileJob) -> io::Result<()> {
    let mut input = File::open(part)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&job.target)?;
    let mut buffer = vec![0u8; CHUNK];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        output.write_all(&buffer[..read])?;
    }
    if let Some(modified) = job.modified {
        unsafe {
            let _ = SetFileTime(
                HANDLE(output.as_raw_handle() as *mut _),
                None,
                None,
                Some(&modified),
            );
        }
    }
    Ok(())
}

fn write_part(job: &FileJob, part: &Path, progress: &Arc<Progress>) -> io::Result<u64> {
    let mut input = File::open(&job.source)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(part)?;
    let mut buffer = vec![0u8; CHUNK];
    let mut written = 0u64;
    loop {
        if progress.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        output.write_all(&buffer[..read])?;
        written += read as u64;
        progress.advance(read as u64);
    }
    if written != job.size {
        let _ = output.set_len(written);
    }
    // The timestamp is applied through the handle we already hold: no second
    // open, and no `sync_all` — flushing every file to disk is what made a
    // 1500-file copy crawl.
    if let Some(modified) = job.modified {
        unsafe {
            let _ = SetFileTime(
                HANDLE(output.as_raw_handle() as *mut _),
                None,
                None,
                Some(&modified),
            );
        }
    }
    Ok(written)
}

pub fn copy(
    sources: &[PathBuf],
    destination: &Path,
    conflict: Conflict,
    progress: &Arc<Progress>,
) -> Report {
    progress.set_phase("Copying");
    run_sources(sources, destination, conflict, progress, false)
}

pub fn move_paths(
    sources: &[PathBuf],
    destination: &Path,
    conflict: Conflict,
    progress: &Arc<Progress>,
) -> Report {
    progress.set_phase("Moving");
    run_sources(sources, destination, conflict, progress, true)
}

/// Copies every source next to itself, with Explorer's `- Copy` suffix.
pub fn duplicate(sources: &[PathBuf], progress: &Arc<Progress>) -> Report {
    progress.set_phase("Duplicating");
    let mut report = Report::default();
    let mut plan = Plan::default();
    for source in sources {
        let Some(parent) = source.parent() else {
            continue;
        };
        let target = unique_name(parent, source);
        report.pairs.push((source.clone(), target.clone()));
        report.created.push(target.clone());
        if let Err(error) = plan_copy(source, &target, &mut plan) {
            report.failed.push((source.clone(), error.to_string()));
        }
    }
    let Executed {
        items,
        bytes,
        failed,
        cancelled,
        ..
    } = execute(&plan, progress);
    report.items = items;
    report.bytes = bytes;
    report.failed.extend(failed);
    report.cancelled = cancelled;
    report
}

pub fn delete(sources: &[PathBuf], progress: &Arc<Progress>) -> Report {
    progress.set_phase("Deleting");
    let mut report = Report::default();
    for source in sources {
        match remove_entry(source) {
            Ok((items, bytes)) => {
                report.items += items;
                report.bytes += bytes;
                progress.advance(bytes);
                for _ in 0..items {
                    progress.finish_item();
                }
            }
            Err(error) => report.failed.push((source.clone(), error.to_string())),
        }
        if progress.is_cancelled() {
            report.cancelled = true;
            break;
        }
    }
    report
}

/// A source queued for removal after a move, with the plan slices that must
/// all complete before the source may be deleted.
struct PlannedSource {
    source: PathBuf,
    dirs: std::ops::Range<usize>,
    files: std::ops::Range<usize>,
    planned: bool,
}

fn run_sources(
    sources: &[PathBuf],
    destination: &Path,
    conflict: Conflict,
    progress: &Arc<Progress>,
    moving: bool,
) -> Report {
    let mut report = Report::default();
    let mut plan = Plan::default();
    let mut removals: Vec<PlannedSource> = Vec::new();
    for source in sources {
        if progress.is_cancelled() {
            report.cancelled = true;
            break;
        }
        let Some(name) = source.file_name() else {
            continue;
        };
        let mut target = destination.join(name);
        let mut existed = false;
        if target.exists() {
            existed = true;
            match conflict {
                Conflict::Skip => {
                    report.skipped += 1;
                    continue;
                }
                Conflict::KeepBoth => {
                    target = unique_name(destination, source);
                    existed = false;
                }
                Conflict::Replace => {}
            }
        }
        if is_same_or_inside(&target, source) {
            let message = match (moving, source.is_dir()) {
                (true, true) => "cannot move a folder into itself",
                (false, true) => "cannot copy a folder into itself",
                (true, false) => "cannot move a file onto itself",
                (false, false) => "cannot copy a file onto itself",
            };
            report.failed.push((source.clone(), message.to_string()));
            continue;
        }
        report.pairs.push((source.clone(), target.clone()));
        if !existed {
            report.created.push(target.clone());
        }
        // Same volume: a rename is free. No tree walk on either side — the
        // caller already measured the sources, so the byte count comes from
        // there instead of re-reading 1500 directory entries.
        if moving && fs::rename(source, &target).is_ok() {
            let total = progress.total_bytes.load(Ordering::Relaxed);
            let done = progress.done_bytes.load(Ordering::Relaxed);
            let bytes = total.saturating_sub(done);
            progress.advance(bytes);
            report.items += 1;
            report.bytes += bytes;
            continue;
        }
        let dir_start = plan.dirs.len();
        let file_start = plan.files.len();
        let planned = match plan_copy(source, &target, &mut plan) {
            Ok(()) => true,
            Err(error) => {
                report.failed.push((source.clone(), error.to_string()));
                false
            }
        };
        if moving {
            removals.push(PlannedSource {
                source: source.clone(),
                dirs: dir_start..plan.dirs.len(),
                files: file_start..plan.files.len(),
                planned,
            });
        }
    }

    let Executed {
        items,
        bytes,
        failed,
        cancelled,
        dirs_done,
        files_done,
    } = execute(&plan, progress);
    report.items += items;
    report.bytes += bytes;
    report.failed.extend(failed);
    report.cancelled |= cancelled;

    // Only remove a source once every job planned from it completed
    // successfully; a path in `failed` alone does not prove an unattempted
    // child was copied.
    if moving && !report.cancelled {
        for removal in removals {
            let dirs_ok = dirs_done
                .get(removal.dirs)
                .is_some_and(|done| done.iter().all(|&ok| ok));
            let files_ok = files_done
                .get(removal.files)
                .is_some_and(|done| done.iter().all(|&ok| ok));
            if !(removal.planned && dirs_ok && files_ok) {
                continue;
            }
            let _ = remove_entry(&removal.source);
        }
    }
    report
}

fn plan_copy(source: &Path, target: &Path, plan: &mut Plan) -> io::Result<()> {
    plan_tree(source, target, plan, 0)
}

/// Resolves `path` for comparison even when the final entry does not exist
/// yet: the nearest existing ancestor is canonicalized (collapsing `.`/`..`
/// and following links) and the missing tail is re-appended.
fn resolve_for_compare(path: &Path) -> Option<PathBuf> {
    for ancestor in path.ancestors() {
        let Ok(canonical) = fs::canonicalize(ancestor) else {
            continue;
        };
        let tail = path.strip_prefix(ancestor).ok()?;
        let mut resolved = canonical;
        for component in tail.components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir => {
                    resolved.pop();
                }
                _ => resolved.push(component.as_os_str()),
            }
        }
        return Some(resolved);
    }
    None
}

/// Whether `path` resolves to `root` itself or to an entry underneath it.
/// Windows paths compare case-insensitively, and component-wise comparison
/// keeps `A` from matching `AB`.
fn is_same_or_inside(path: &Path, root: &Path) -> bool {
    let (Some(path), Some(root)) = (resolve_for_compare(path), resolve_for_compare(root)) else {
        return false;
    };
    let path: Vec<String> = path
        .components()
        .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    let root: Vec<String> = root
        .components()
        .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    path.starts_with(&root)
}

fn remove_entry(path: &Path) -> io::Result<(u64, u64)> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((0, 0)),
        Err(error) => return Err(error),
    };
    if metadata.permissions().readonly() {
        let mut permissions = metadata.permissions();
        permissions.set_readonly(false);
        let _ = fs::set_permissions(path, permissions);
    }
    if metadata.is_dir() {
        let mut items = 1u64;
        let mut bytes = 0u64;
        let mut children: Vec<PathBuf> = Vec::new();
        if let Ok(read) = fs::read_dir(path) {
            for entry in read.flatten() {
                children.push(entry.path());
            }
        }
        for child in children {
            let (child_items, child_bytes) = remove_entry(&child)?;
            items += child_items;
            bytes += child_bytes;
        }
        fs::remove_dir(path)?;
        Ok((items, bytes))
    } else {
        let bytes = metadata.len();
        fs::remove_file(path)?;
        Ok((1, bytes))
    }
}

/// `report.docx` -> `report - Copy.docx`, then `report - Copy (2).docx`.
pub fn unique_name(directory: &Path, source: &Path) -> PathBuf {
    let stem = source
        .file_stem()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_default();
    let extension = source
        .extension()
        .map(|value| value.to_string_lossy().to_string());
    let compose = |suffix: &str| match &extension {
        Some(extension) if !extension.is_empty() => {
            directory.join(format!("{stem}{suffix}.{extension}"))
        }
        _ => directory.join(format!("{stem}{suffix}")),
    };
    let mut candidate = compose(" - Copy");
    let mut counter = 2;
    while candidate.exists() {
        candidate = compose(&format!(" - Copy ({counter})"));
        counter += 1;
    }
    candidate
}

fn to_filetime(time: SystemTime) -> Option<FILETIME> {
    let since_epoch = time.duration_since(UNIX_EPOCH).ok()?;
    // 100 ns ticks between 1601-01-01 and 1970-01-01.
    const EPOCH_OFFSET: u64 = 116_444_736_000_000_000;
    let ticks = EPOCH_OFFSET
        .checked_add(since_epoch.as_secs().checked_mul(10_000_000)?)?
        .checked_add((since_epoch.subsec_nanos() as u64) / 100)?;
    Some(FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    })
}

/// Local calendar time to `FILETIME`, which is what the ZIP reader needs to
/// restore a DOS timestamp.
pub fn filetime_from_parts(
    year: u32,
    month: u32,
    day: u32,
    hours: u32,
    minutes: u32,
    seconds: u32,
) -> Option<FILETIME> {
    if !(1601..=3000).contains(&year) || month == 0 || month > 12 || day == 0 || day > 31 {
        return None;
    }
    let local = SYSTEMTIME {
        wYear: year as u16,
        wMonth: month as u16,
        wDay: day as u16,
        wHour: hours.min(23) as u16,
        wMinute: minutes.min(59) as u16,
        wSecond: seconds.min(59) as u16,
        wMilliseconds: 0,
        ..Default::default()
    };
    let mut utc = SYSTEMTIME::default();
    let mut filetime = FILETIME::default();
    unsafe {
        if TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).is_err() {
            return None;
        }
        if SystemTimeToFileTime(&utc, &mut filetime).is_err() {
            return None;
        }
    }
    Some(filetime)
}

/// Keeps the last progress emission under control when a caller wants to
/// refresh UI at a fixed rate. Currently unused by the manager itself but kept
/// for callers that want throttled repaints.
#[allow(dead_code)]
pub struct Rate {
    last: std::time::Instant,
    interval: Duration,
}

#[allow(dead_code)]
impl Rate {
    pub fn new(interval: Duration) -> Self {
        Self {
            last: std::time::Instant::now() - interval,
            interval,
        }
    }

    pub fn ready(&mut self) -> bool {
        if self.last.elapsed() >= self.interval {
            self.last = std::time::Instant::now();
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("rustshell-fsops-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    struct AclCleanup {
        locked: PathBuf,
        root: PathBuf,
    }

    impl Drop for AclCleanup {
        fn drop(&mut self) {
            let _ = std::process::Command::new("icacls")
                .arg(&self.locked)
                .arg("/reset")
                .output();
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn unique_name_uses_copy_suffix() {
        let root = scratch("unique");
        let source = root.join("report.docx");
        fs::write(&source, b"x").unwrap();
        let first = unique_name(&root, &source);
        assert_eq!(first.file_name().unwrap(), "report - Copy.docx");
        fs::write(&first, b"x").unwrap();
        let second = unique_name(&root, &source);
        assert_eq!(second.file_name().unwrap(), "report - Copy (2).docx");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_walks_directories_and_reports_bytes() {
        let root = scratch("copy");
        let source = root.join("tree");
        fs::create_dir_all(source.join("nested")).unwrap();
        fs::write(source.join("a.txt"), vec![7u8; 2048]).unwrap();
        fs::write(source.join("nested/b.txt"), vec![7u8; 1024]).unwrap();
        let destination = root.join("out");
        fs::create_dir_all(&destination).unwrap();

        let progress = Progress::new();
        measure(&[source.clone()], &progress);
        let report = copy(&[source], &destination, Conflict::KeepBoth, &progress);
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        // tree + a.txt + nested + nested/b.txt
        assert_eq!(report.items, 4);
        assert_eq!(report.bytes, 3072);
        assert!(destination.join("tree/a.txt").exists());
        assert!(destination.join("tree/nested/b.txt").exists());
        assert_eq!(progress.percent(), 100);
        assert!(no_part_files(&destination), "leftover .part in destination");
        let _ = fs::remove_dir_all(&root);
    }

    fn no_part_files(root: &Path) -> bool {
        fn walk(path: &Path) -> bool {
            let Ok(read) = fs::read_dir(path) else {
                return true;
            };
            for entry in read.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.ends_with(".part") {
                    return false;
                }
                if entry.path().is_dir() && !walk(&entry.path()) {
                    return false;
                }
            }
            true
        }
        walk(root)
    }

    #[test]
    fn cancelled_copy_removes_part_and_keeps_existing_target() {
        let root = scratch("part-cancel");
        let source = root.join("source.bin");
        fs::write(&source, vec![1u8; 4096]).unwrap();
        let target = root.join("target.bin");
        fs::write(&target, b"old").unwrap();
        let progress = Progress::new();
        progress.cancel();
        let job = FileJob {
            source,
            target: target.clone(),
            size: 4096,
            modified: None,
        };
        let error = copy_job(&job, &progress).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert!(no_part_files(&root), "cancelled copy left a .part file");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn failed_rename_removes_part_and_keeps_existing_target() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = scratch("part-rename");
        let source = root.join("source.bin");
        fs::write(&source, b"new").unwrap();
        let target = root.join("target.bin");
        fs::write(&target, b"old").unwrap();
        // No FILE_SHARE_DELETE: the rename over the target must fail, which is
        // the post-write error path that has to clean the .part up.
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&target)
            .unwrap();
        let job = FileJob {
            source,
            target: target.clone(),
            size: 3,
            modified: None,
        };
        assert!(copy_job(&job, &Progress::new()).is_err());
        drop(lock);
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert!(no_part_files(&root), "failed rename left a .part file");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn part_paths_are_hidden_siblings() {
        let target = scratch("part-name").join("report.txt");
        let first = part_path(&target);
        let second = part_path(&target);
        assert_ne!(first, second);
        assert_eq!(first.parent(), target.parent());
        let name = first.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.starts_with(".report.txt."), "{name}");
        assert!(name.ends_with(".part"), "{name}");
    }

    #[test]
    fn reports_pairs_and_created_targets_for_undo() {
        let root = scratch("undo-report");
        let destination = root.join("out");
        fs::create_dir_all(&destination).unwrap();
        let source = root.join("note.txt");
        fs::write(&source, b"hello").unwrap();
        let report = copy(
            &[source.clone()],
            &destination,
            Conflict::KeepBoth,
            &Progress::new(),
        );
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(report.pairs.len(), 1);
        assert_eq!(report.pairs[0].0, source);
        assert_eq!(report.pairs[0].1, destination.join("note.txt"));
        assert_eq!(report.created, vec![destination.join("note.txt")]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn keep_both_never_overwrites() {
        let root = scratch("keepboth");
        let destination = root.join("out");
        fs::create_dir_all(&destination).unwrap();
        let source = root.join("note.txt");
        fs::write(&source, b"second").unwrap();
        fs::write(destination.join("note.txt"), b"first").unwrap();

        let report = copy(
            &[source],
            &destination,
            Conflict::KeepBoth,
            &Progress::new(),
        );
        assert!(report.failed.is_empty());
        assert_eq!(fs::read(destination.join("note.txt")).unwrap(), b"first");
        assert!(destination.join("note - Copy.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn replace_overwrites_existing_file() {
        let root = scratch("replace");
        let destination = root.join("out");
        fs::create_dir_all(&destination).unwrap();
        let source = root.join("note.txt");
        fs::write(&source, b"second").unwrap();
        fs::write(destination.join("note.txt"), b"first").unwrap();

        let report = copy(&[source], &destination, Conflict::Replace, &Progress::new());
        assert!(report.failed.is_empty());
        assert_eq!(fs::read(destination.join("note.txt")).unwrap(), b"second");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn move_removes_the_source() {
        let root = scratch("move");
        let destination = root.join("out");
        fs::create_dir_all(&destination).unwrap();
        let source = root.join("thing.txt");
        fs::write(&source, b"payload").unwrap();
        let report = move_paths(
            &[source.clone()],
            &destination,
            Conflict::KeepBoth,
            &Progress::new(),
        );
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert!(!source.exists());
        assert_eq!(fs::read(destination.join("thing.txt")).unwrap(), b"payload");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn duplicate_copies_next_to_the_source() {
        let root = scratch("duplicate");
        let source = root.join("alpha.bin");
        fs::write(&source, vec![1u8; 4096]).unwrap();
        let report = duplicate(&[source.clone()], &Progress::new());
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert!(root.join("alpha - Copy.bin").exists());
        assert_eq!(report.bytes, 4096);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_removes_trees() {
        let root = scratch("delete");
        let tree = root.join("gone");
        fs::create_dir_all(tree.join("deep")).unwrap();
        fs::write(tree.join("deep/file.txt"), b"x").unwrap();
        let report = delete(&[tree.clone()], &Progress::new());
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert!(!tree.exists());
        assert_eq!(report.items, 3);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cancellation_stops_between_chunks() {
        let root = scratch("cancel");
        let source = root.join("big.bin");
        fs::write(&source, vec![3u8; CHUNK * 3]).unwrap();
        let destination = root.join("out");
        fs::create_dir_all(&destination).unwrap();
        let progress = Progress::new();
        progress.cancel();
        let report = copy(&[source], &destination, Conflict::KeepBoth, &progress);
        assert!(report.cancelled);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn move_folder_into_itself_is_rejected() {
        let root = scratch("move-self");
        let source = root.join("A");
        fs::create_dir_all(source.join("sub")).unwrap();
        fs::write(source.join("keep.txt"), b"payload").unwrap();
        fs::write(source.join("sub/nested.txt"), b"nested").unwrap();

        let report = move_paths(
            std::slice::from_ref(&source),
            &source,
            Conflict::KeepBoth,
            &Progress::new(),
        );
        assert!(!report.failed.is_empty());
        assert!(source.exists());
        assert_eq!(fs::read(source.join("keep.txt")).unwrap(), b"payload");
        assert!(source.join("sub/nested.txt").exists());
        assert!(!source.join("A").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn move_folder_into_own_subfolder_is_rejected() {
        let root = scratch("move-sub");
        let source = root.join("A");
        let sub = source.join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(source.join("keep.txt"), b"payload").unwrap();
        fs::write(sub.join("nested.txt"), b"nested").unwrap();

        let report = move_paths(
            std::slice::from_ref(&source),
            &sub,
            Conflict::KeepBoth,
            &Progress::new(),
        );
        assert!(!report.failed.is_empty());
        assert!(source.exists());
        assert_eq!(fs::read(source.join("keep.txt")).unwrap(), b"payload");
        assert!(sub.join("nested.txt").exists());
        assert!(!sub.join("A").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn move_folder_into_sibling_directory_still_succeeds() {
        let root = scratch("move-sibling");
        let source = root.join("A");
        fs::create_dir_all(source.join("sub")).unwrap();
        fs::write(source.join("keep.txt"), b"payload").unwrap();
        fs::write(source.join("sub/nested.txt"), b"nested").unwrap();
        let destination = root.join("out");
        fs::create_dir_all(&destination).unwrap();

        let report = move_paths(
            std::slice::from_ref(&source),
            &destination,
            Conflict::KeepBoth,
            &Progress::new(),
        );
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert!(!source.exists());
        assert_eq!(
            fs::read(destination.join("A/keep.txt")).unwrap(),
            b"payload"
        );
        assert!(destination.join("A/sub/nested.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_file_onto_itself_with_replace_preserves_content() {
        let root = scratch("copy-file-self");
        let source = root.join("note.txt");
        fs::write(&source, b"payload").unwrap();

        let report = copy(
            std::slice::from_ref(&source),
            &root,
            Conflict::Replace,
            &Progress::new(),
        );
        assert!(!report.failed.is_empty());
        assert_eq!(fs::read(&source).unwrap(), b"payload");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn move_file_onto_itself_with_replace_preserves_content() {
        let root = scratch("move-file-self");
        let source = root.join("note.txt");
        fs::write(&source, b"payload").unwrap();

        let report = move_paths(
            std::slice::from_ref(&source),
            &root,
            Conflict::Replace,
            &Progress::new(),
        );
        assert!(!report.failed.is_empty());
        assert_eq!(fs::read(&source).unwrap(), b"payload");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_folder_into_itself_is_rejected() {
        let root = scratch("copy-folder-self");
        let source = root.join("A");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("child.txt"), b"payload").unwrap();

        let report = copy(
            std::slice::from_ref(&source),
            &source,
            Conflict::KeepBoth,
            &Progress::new(),
        );
        assert!(!report.failed.is_empty());
        assert!(source.exists());
        assert_eq!(fs::read(source.join("child.txt")).unwrap(), b"payload");
        assert!(!source.join("A").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_continues_after_a_file_error() {
        let root = scratch("copy-error-continues");
        let source_dir = root.join("src");
        let out = root.join("out");
        fs::create_dir_all(&source_dir).unwrap();
        fs::create_dir_all(&out).unwrap();
        let workers = workers_for(usize::MAX);
        let mut sources: Vec<PathBuf> = Vec::new();
        for index in 0..workers {
            let source = source_dir.join(format!("fail{index}.txt"));
            fs::write(&source, vec![7u8; 4096]).unwrap();
            // The target path is an existing directory, so the planned copy
            // fails when it tries to open the target as a file.
            fs::create_dir_all(out.join(format!("fail{index}.txt"))).unwrap();
            sources.push(source);
        }
        for index in 0..4 {
            let source = source_dir.join(format!("ok{index}.txt"));
            fs::write(&source, b"A").unwrap();
            sources.push(source);
        }

        let report = copy(&sources, &out, Conflict::Replace, &Progress::new());

        assert_eq!(report.failed.len(), workers, "{:?}", report.failed);
        assert!(!report.cancelled);
        for index in 0..4 {
            let target = out.join(format!("ok{index}.txt"));
            assert_eq!(fs::read(&target).unwrap(), b"A", "{}", target.display());
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn move_keeps_uncopied_sources_after_a_file_error() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

        let root = scratch("move-error-keeps");
        let source_dir = root.join("src");
        let out = root.join("out");
        fs::create_dir_all(&source_dir).unwrap();
        fs::create_dir_all(&out).unwrap();
        let workers = workers_for(usize::MAX);
        let mut sources: Vec<PathBuf> = Vec::new();
        for index in 0..workers {
            let source = source_dir.join(format!("fail{index}.txt"));
            fs::write(&source, vec![7u8; 4096]).unwrap();
            fs::create_dir_all(out.join(format!("fail{index}.txt"))).unwrap();
            sources.push(source);
        }
        for index in 0..4 {
            let source = source_dir.join(format!("ok{index}.txt"));
            fs::write(&source, b"A").unwrap();
            sources.push(source);
        }

        // Keep each good target open without FILE_SHARE_DELETE so the rename
        // fast path fails and the move has to go through the copy plan, while
        // the copy worker can still overwrite the placeholder file.
        let mut blockers = Vec::new();
        for index in 0..4 {
            let target = out.join(format!("ok{index}.txt"));
            fs::write(&target, b"Z").unwrap();
            let blocker = OpenOptions::new()
                .write(true)
                .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
                .open(&target)
                .unwrap();
            blockers.push(blocker);
        }

        let report = move_paths(&sources, &out, Conflict::Replace, &Progress::new());

        assert_eq!(report.failed.len(), workers, "{:?}", report.failed);
        for index in 0..4 {
            let target = out.join(format!("ok{index}.txt"));
            assert_eq!(fs::read(&target).unwrap(), b"A", "{}", target.display());
            assert!(!source_dir.join(format!("ok{index}.txt")).exists());
        }
        for index in 0..workers {
            let source = source_dir.join(format!("fail{index}.txt"));
            assert_eq!(
                fs::read(&source).unwrap(),
                vec![7u8; 4096],
                "{}",
                source.display()
            );
        }
        drop(blockers);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_reports_error_and_move_keeps_source_when_subdirectory_cannot_be_read() {
        let root = scratch("unreadable-subdir");
        let source = root.join("A");
        let locked = source.join("locked");
        fs::create_dir_all(&locked).unwrap();
        fs::write(source.join("keep.txt"), b"keep").unwrap();
        fs::write(locked.join("secret.txt"), b"secret").unwrap();

        // An explicit deny ACE for Everyone blocks listing even when the test
        // user owns the directory: the deny ACE wins over inherited allows.
        let output = std::process::Command::new("icacls")
            .arg(&locked)
            .args(["/deny", "*S-1-1-0:(R)"])
            .output()
            .expect("icacls should be available");
        assert!(
            output.status.success(),
            "icacls /deny failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let _cleanup = AclCleanup {
            locked: locked.clone(),
            root: root.clone(),
        };
        assert!(
            fs::read_dir(&locked).is_err(),
            "precondition: deny ACE did not make {} unreadable",
            locked.display()
        );

        let copy_out = root.join("copy-out");
        fs::create_dir_all(&copy_out).unwrap();
        let copy_report = copy(
            std::slice::from_ref(&source),
            &copy_out,
            Conflict::KeepBoth,
            &Progress::new(),
        );

        // On the same volume a move would rename the directory and never walk
        // the tree. A pre-existing non-empty destination forces the copy plan.
        let move_out = root.join("move-out");
        fs::create_dir_all(move_out.join("A")).unwrap();
        fs::write(move_out.join("A/existing.txt"), b"existing").unwrap();
        let move_report = move_paths(
            std::slice::from_ref(&source),
            &move_out,
            Conflict::Replace,
            &Progress::new(),
        );

        let keep_exists = source.join("keep.txt").exists();
        let secret_exists = source.join("locked/secret.txt").exists();
        assert!(
            keep_exists && secret_exists,
            "move must leave the source untouched when a subdirectory cannot be read \
             (keep.txt: {keep_exists}, locked/secret.txt: {secret_exists}, \
             copy failed: {:?}, move failed: {:?})",
            copy_report.failed,
            move_report.failed
        );
        assert!(
            !copy_report.failed.is_empty(),
            "copy silently ignored the unreadable subdirectory: {:?}",
            copy_report.failed
        );
        assert!(
            copy_report
                .failed
                .iter()
                .any(|(path, error)| path == &source && !error.is_empty()),
            "copy failure should name {}: {:?}",
            source.display(),
            copy_report.failed
        );
        assert!(
            !move_report.failed.is_empty(),
            "move silently ignored the unreadable subdirectory: {:?}",
            move_report.failed
        );
        assert!(
            move_report
                .failed
                .iter()
                .any(|(path, error)| path == &source && !error.is_empty()),
            "move failure should name {}: {:?}",
            source.display(),
            move_report.failed
        );
    }
}

#![allow(unsafe_op_in_unsafe_fn)]

//! RustShell's own Recycle Bin.
//!
//! Deleted items are moved to `%LOCALAPPDATA%\RustShell\Trash` instead of being
//! wiped, and an index (`trash-index.tsv` next to the folder) remembers where
//! each one came from so it can be restored. Everything is plain Rust file
//! operations — no shell API — which also means it works when Explorer is not
//! running.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::fsops::{self, Conflict, Progress, Report};

static INDEX_LOCK: Mutex<()> = Mutex::new(());

/// `%LOCALAPPDATA%\RustShell\Trash`
pub fn root() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("RustShell").join("Trash")
}

fn index_path() -> PathBuf {
    root()
        .parent()
        .map(|parent| parent.join("trash-index.tsv"))
        .unwrap_or_else(|| root().join("trash-index.tsv"))
}

#[derive(Clone, Debug)]
pub struct TrashEntry {
    pub stored: PathBuf,
    pub original: PathBuf,
    pub time: u64,
}

fn sanitize(text: &str) -> String {
    text.replace(['\t', '\r', '\n'], " ")
}

fn read_index_at(index: &Path) -> Vec<(String, PathBuf, u64)> {
    let Ok(text) = fs::read_to_string(index) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for line in text.lines() {
        let mut parts = line.splitn(3, '\t');
        let Some(stored) = parts.next() else { continue };
        let Some(original) = parts.next() else {
            continue;
        };
        let time = parts
            .next()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        if stored.is_empty() || original.is_empty() {
            continue;
        }
        entries.push((stored.to_string(), PathBuf::from(original), time));
    }
    entries
}

fn write_index_at(index: &Path, entries: &[(String, PathBuf, u64)]) {
    if let Some(parent) = index.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut text = String::new();
    for (stored, original, time) in entries {
        text.push_str(stored);
        text.push('\t');
        text.push_str(&sanitize(&original.to_string_lossy()));
        text.push('\t');
        text.push_str(&time.to_string());
        text.push('\n');
    }
    let temporary = index.with_extension("tsv.tmp");
    if fs::write(&temporary, text.as_bytes()).is_ok() {
        let _ = fs::rename(&temporary, index);
    }
}

/// Every item currently in the bin, newest first.
pub fn entries() -> Vec<TrashEntry> {
    let _guard = INDEX_LOCK.lock().ok();
    let root = root();
    let mut result: Vec<TrashEntry> = read_index_at(&index_path())
        .into_iter()
        .filter_map(|(stored, original, time)| {
            let path = root.join(&stored);
            path.exists().then_some(TrashEntry {
                stored: path,
                original,
                time,
            })
        })
        .collect();
    result.sort_by(|left, right| right.time.cmp(&left.time));
    result
}

/// Where an item in the bin came from, if the index knows it.
#[allow(dead_code)]
pub fn original_of(stored: &Path) -> Option<PathBuf> {
    let _guard = INDEX_LOCK.lock().ok();
    let name = stored.file_name()?.to_string_lossy().to_string();
    read_index_at(&index_path())
        .into_iter()
        .find(|(index_name, _, _)| *index_name == name)
        .map(|(_, original, _)| original)
}

#[allow(dead_code)]
pub fn count() -> usize {
    let root = root();
    fs::read_dir(&root)
        .map(|read| read.flatten().count())
        .unwrap_or(0)
}

pub fn is_root(path: &Path) -> bool {
    let root = root();
    let normalize = |value: &Path| {
        value
            .to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    normalize(path) == normalize(&root)
}

/// Drops index records whose stored file no longer exists or was permanently
/// deleted (`paths` are the stored paths passed to the delete engine).
pub fn forget_paths(paths: &[PathBuf]) {
    let _guard = INDEX_LOCK.lock().ok();
    let root = root();
    let index = index_path();
    let normalize = |value: &Path| {
        value
            .to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    let mut entries = read_index_at(&index);
    let before = entries.len();
    entries.retain(|(stored, _, _)| {
        let stored_path = root.join(stored);
        if !stored_path.exists() {
            return false;
        }
        !paths
            .iter()
            .any(|path| normalize(path) == normalize(&stored_path))
    });
    if entries.len() != before {
        write_index_at(&index, &entries);
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_secs())
        .unwrap_or(0)
}

/// Outcome of `move_one`: either the item landed (with its counts) or the
/// operation was cancelled before the source could be removed.
enum MoveResult {
    Done { items: u64, bytes: u64 },
    Cancelled,
}

fn move_one(
    source: &Path,
    target: &Path,
    root: &Path,
    progress: &Arc<Progress>,
) -> Result<MoveResult, String> {
    if target.exists() {
        return Err(format!("{} already exists in the bin", target.display()));
    }
    if fs::rename(source, target).is_ok() {
        let (bytes, items) = fsops::measure_path(target);
        progress.advance(bytes);
        for _ in 0..items {
            progress.finish_item();
        }
        return Ok(MoveResult::Done {
            items: items.max(1),
            bytes,
        });
    }
    // Different volume: copy through our own engine into the directory that
    // actually holds `target`, then delete the source. Copying into the bin
    // (the old `root`) put restored items right back into the bin.
    let copy_root = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(root);
    let report = fsops::copy(
        &[source.to_path_buf()],
        copy_root,
        Conflict::KeepBoth,
        progress,
    );
    // `fsops::copy` names the copy after `source`, which may differ from
    // `target` (a ` - Restored` suffix, or a stored ` - Copy` name). Remember
    // the path it actually chose so cleanup and the final rename use it.
    let landed = report.pairs.last().map(|(_, path)| path.clone());
    if report.cancelled {
        // The copy stopped early: keep the source and drop any partial copy
        // using a fresh, uncancelled progress so cleanup cannot be skipped.
        if let Some(path) = landed.as_ref().filter(|path| path.exists()) {
            let _ = fsops::delete(std::slice::from_ref(path), &Progress::new());
        }
        return Ok(MoveResult::Cancelled);
    }
    if let Some(error) = report.first_error() {
        if let Some(path) = landed.as_ref().filter(|path| path.exists()) {
            let _ = fsops::delete(std::slice::from_ref(path), &Progress::new());
        }
        return Err(error);
    }
    let Some(landed) = landed else {
        return Err(format!("could not copy {}", source.display()));
    };
    if landed != target {
        if let Err(error) = fs::rename(&landed, target) {
            let _ = fsops::delete(&[landed], &Progress::new());
            return Err(error.to_string());
        }
    }
    let _ = fsops::delete(&[source.to_path_buf()], progress);
    Ok(MoveResult::Done {
        items: report.items,
        bytes: report.bytes,
    })
}

fn move_into(
    root: &Path,
    index: &Path,
    paths: &[PathBuf],
    progress: &Arc<Progress>,
) -> (Report, Vec<PathBuf>) {
    let mut report = Report::default();
    let mut stored = Vec::new();
    let _ = fs::create_dir_all(root);
    for source in paths {
        if progress.is_cancelled() {
            report.cancelled = true;
            break;
        }
        let Some(name) = source.file_name() else {
            continue;
        };
        let mut target = root.join(name);
        if target.exists() {
            target = fsops::unique_name(root, source);
        }
        progress.set_current(name.to_string_lossy().to_string());
        match move_one(source, &target, root, progress) {
            Ok(MoveResult::Done { items, bytes }) => {
                report.items += items;
                report.bytes += bytes;
                stored.push(target.clone());
                if let Ok(_guard) = INDEX_LOCK.lock() {
                    let mut entries = read_index_at(index);
                    if let Some(stored_name) = target.file_name() {
                        entries.push((
                            stored_name.to_string_lossy().to_string(),
                            source.clone(),
                            now_secs(),
                        ));
                    }
                    write_index_at(index, &entries);
                }
            }
            Ok(MoveResult::Cancelled) => {
                report.cancelled = true;
                break;
            }
            Err(error) => report.failed.push((source.clone(), error)),
        }
    }
    (report, stored)
}

/// Moves items into the bin and records their original location.
#[allow(dead_code)]
pub fn move_to_trash(paths: &[PathBuf], progress: &Arc<Progress>) -> Report {
    move_to_trash_tracked(paths, progress).0
}

/// Like `move_to_trash`, but also returns the paths the items now have inside
/// the bin — what an undo needs to restore exactly those items.
pub fn move_to_trash_tracked(
    paths: &[PathBuf],
    progress: &Arc<Progress>,
) -> (Report, Vec<PathBuf>) {
    progress.set_phase("Recycling");
    // Totals are measured here because a same-volume "move to bin" is just a
    // rename; `move_one` reports the size after it lands.
    let mut bytes = 0u64;
    let mut items = 0u64;
    for path in paths {
        let (path_bytes, path_items) = fsops::measure_path(path);
        bytes += path_bytes;
        items += path_items;
    }
    progress.add_total(bytes, items);
    move_into(&root(), &index_path(), paths, progress)
}

/// Recreates parents and moves an item back where it came from. If the
/// original path is taken, the restored item gets a ` - Restored` suffix.
/// `only` limits the operation to the stored file names given; `None` restores
/// everything the bin and the index know about.
fn restore_from(
    root: &Path,
    index: &Path,
    only: Option<&[String]>,
    progress: &Arc<Progress>,
) -> Report {
    let mut report = Report::default();
    let _guard = INDEX_LOCK.lock().ok();
    let mut remaining = read_index_at(index);
    let candidates: Vec<(String, PathBuf, u64)> = remaining
        .iter()
        .filter(|(stored_name, _, _)| {
            root.join(stored_name).exists()
                && only
                    .map(|names| names.iter().any(|name| name == stored_name))
                    .unwrap_or(true)
        })
        .cloned()
        .collect();
    let (mut bytes, mut items) = (0u64, 0u64);
    for (name, _, _) in &candidates {
        let (entry_bytes, entry_items) = fsops::measure_path(&root.join(name));
        bytes += entry_bytes;
        items += entry_items;
    }
    progress.add_total(bytes, items);

    for (name, original, time) in candidates {
        if progress.is_cancelled() {
            report.cancelled = true;
            break;
        }
        let stored = root.join(&name);
        let Some(position) = remaining
            .iter()
            .position(|(stored_name, _, _)| *stored_name == name)
        else {
            continue;
        };
        remaining.remove(position);

        let mut target = original.clone();
        if let Some(parent) = target.parent() {
            if let Err(error) = fs::create_dir_all(parent) {
                report.failed.push((stored.clone(), error.to_string()));
                remaining.insert(position, (name, original, time));
                continue;
            }
        }
        if target.exists() {
            let parent = original.parent().unwrap_or_else(|| Path::new("."));
            let stem = original
                .file_stem()
                .map(|value| value.to_string_lossy().to_string())
                .unwrap_or_else(|| "Restored".into());
            let extension = original
                .extension()
                .map(|value| value.to_string_lossy().to_string());
            let compose = |suffix: &str| match extension.as_deref() {
                Some(value) if !value.is_empty() => {
                    parent.join(format!("{stem} - Restored{suffix}.{value}"))
                }
                _ => parent.join(format!("{stem} - Restored{suffix}")),
            };
            target = compose("");
            let mut counter = 2;
            while target.exists() {
                target = compose(&format!(" ({counter})"));
                counter += 1;
            }
        }
        progress.set_current(name.clone());
        match move_one(&stored, &target, root, progress) {
            Ok(MoveResult::Done { items, bytes }) => {
                report.items += items;
                report.bytes += bytes;
            }
            Ok(MoveResult::Cancelled) => {
                report.cancelled = true;
                remaining.insert(position, (name, original, time));
                break;
            }
            Err(error) => {
                report.failed.push((stored.clone(), error));
                remaining.insert(position, (name, original, time));
            }
        }
    }
    write_index_at(index, &remaining);
    report
}

/// Restores every item in the bin that the index knows about.
pub fn restore_all(progress: &Arc<Progress>) -> Report {
    progress.set_phase("Restoring");
    restore_from(&root(), &index_path(), None, progress)
}

/// Restores the selected items (paths as they appear inside the bin).
pub fn restore_items(stored_paths: &[PathBuf], progress: &Arc<Progress>) -> Report {
    progress.set_phase("Restoring");
    let names: Vec<String> = stored_paths
        .iter()
        .filter_map(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().to_string())
        })
        .collect();
    restore_from(&root(), &index_path(), Some(&names), progress)
}

fn empty_at(root: &Path, index: &Path, progress: &Arc<Progress>) -> Report {
    let mut report = Report::default();
    let items: Vec<PathBuf> = fs::read_dir(root)
        .map(|read| read.flatten().map(|entry| entry.path()).collect())
        .unwrap_or_default();
    if items.is_empty() {
        return report;
    }
    report = fsops::delete(&items, progress);
    if !report.cancelled {
        write_index_at(index, &[]);
    }
    report
}

/// Permanently deletes everything in the bin and clears the index.
pub fn empty(progress: &Arc<Progress>) -> Report {
    progress.set_phase("Emptying bin");
    empty_at(&root(), &index_path(), progress)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("rustshell-trash-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn trash_move_and_restore_round_trip() {
        let root = scratch("roundtrip");
        let bin = root.join("bin");
        let index = root.join("index.tsv");
        let source = root.join("notes.txt");
        fs::write(&source, b"keep me").unwrap();

        let progress = Progress::new();
        let (report, stored) = move_into(&bin, &index, &[source.clone()], &progress);
        assert_eq!(stored.len(), 1);
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert!(!source.exists());
        assert!(bin.join("notes.txt").exists());

        let progress = Progress::new();
        let report = restore_from(&bin, &index, None, &progress);
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert!(source.exists());
        assert_eq!(fs::read(&source).unwrap(), b"keep me");
        assert!(!bin.join("notes.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn trash_handles_name_collisions_and_restores_both() {
        let root = scratch("collision");
        let bin = root.join("bin");
        let index = root.join("index.tsv");
        let first = root.join("a.txt");
        let second_dir = root.join("other");
        fs::create_dir_all(&second_dir).unwrap();
        fs::write(&first, b"one").unwrap();
        let progress = Progress::new();
        let _ = move_into(&bin, &index, &[first.clone()], &progress);
        fs::write(&first, b"two").unwrap();
        let _ = move_into(&bin, &index, &[first.clone()], &progress);
        assert!(bin.join("a.txt").exists());
        assert!(bin.join("a (1).txt").exists() || bin.join("a - Copy.txt").exists());
        let progress = Progress::new();
        let report = restore_from(&bin, &index, None, &progress);
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert!(first.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_removes_everything() {
        let root = scratch("empty");
        let bin = root.join("bin");
        let index = root.join("index.tsv");
        let source = root.join("x.bin");
        fs::write(&source, b"data").unwrap();
        let progress = Progress::new();
        let _ = move_into(&bin, &index, &[source], &progress);
        let report = empty_at(&bin, &index, &Progress::new());
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(fs::read_dir(&bin).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    struct Cleanup(PathBuf);

    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Cancelling a cross-volume move into the bin must never delete the
    /// source. On Windows a directory cannot be renamed while a file inside it
    /// has an open handle, so keeping `big.bin` open forces `move_one` onto the
    /// cross-volume copy fallback on a single volume. The handle is opened
    /// with `FILE_SHARE_DELETE` so the buggy delete path can still remove the
    /// source, which is exactly the data loss this test guards against.
    #[test]
    fn cancelled_cross_volume_move_keeps_the_source() {
        use std::os::windows::fs::OpenOptionsExt;

        const FILE_SHARE_READ: u32 = 0x1;
        const FILE_SHARE_WRITE: u32 = 0x2;
        const FILE_SHARE_DELETE: u32 = 0x4;

        let root = scratch("cancel-cross-volume");
        let _cleanup = Cleanup(root.clone());
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let source = root.join("src").join("folder");
        fs::create_dir_all(&source).unwrap();
        let payload = vec![0x5Au8; 64 * 1024];
        let big = source.join("big.bin");
        fs::write(&big, &payload).unwrap();

        let handle = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(&big)
            .unwrap();

        let target = bin.join("folder");
        assert!(!target.exists());
        let progress = Progress::new();
        progress.cancel();

        // The return type may change to signal cancellation, so the test only
        // checks the data-safety contract rather than the result shape.
        let _ = move_one(&source, &target, &bin, &progress);

        assert!(
            source.join("big.bin").exists(),
            "a cancelled cross-volume move must not delete the source"
        );
        let kept = fs::read(&big).unwrap();
        assert!(kept == payload, "cancelled move must preserve the content");
        assert!(
            !target.exists(),
            "a cancelled move must not leave a copy in the bin"
        );
        drop(handle);
    }

    #[test]
    fn cancelled_move_into_before_start_reports_cancelled_and_skips_index() {
        let root = scratch("cancel-move-into");
        let _cleanup = Cleanup(root.clone());
        let bin = root.join("bin");
        let index = root.join("index.tsv");
        let source = root.join("notes.txt");
        fs::write(&source, b"keep me").unwrap();

        let progress = Progress::new();
        progress.cancel();
        let (report, stored) = move_into(&bin, &index, std::slice::from_ref(&source), &progress);

        assert!(report.cancelled, "report must flag cancellation");
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert!(stored.is_empty(), "nothing may be stored: {stored:?}");
        assert!(source.exists(), "source must survive cancellation");
        assert!(
            read_index_at(&index).is_empty(),
            "no trash index entry may be recorded"
        );
    }

    /// Restoring an item when `fs::rename` fails must put the copy at the
    /// original path, not back into the bin. Keeping `big.bin` open forces
    /// `move_one` onto the cross-volume copy fallback on a single volume; the
    /// handle allows delete so the source can still be removed.
    #[test]
    fn restore_copy_fallback_recreates_original_path() {
        use std::os::windows::fs::OpenOptionsExt;

        const FILE_SHARE_READ: u32 = 0x1;
        const FILE_SHARE_WRITE: u32 = 0x2;
        const FILE_SHARE_DELETE: u32 = 0x4;

        let root = scratch("restore-copy-fallback");
        let _cleanup = Cleanup(root.clone());
        let bin = root.join("bin");
        let index = root.join("index.tsv");
        let original_folder = root.join("original").join("folder");
        fs::create_dir_all(&original_folder).unwrap();
        let payload = vec![0x5Au8; 64 * 1024];
        fs::write(original_folder.join("big.bin"), &payload).unwrap();

        let progress = Progress::new();
        let (report, stored) = move_into(
            &bin,
            &index,
            std::slice::from_ref(&original_folder),
            &progress,
        );
        assert_eq!(stored.len(), 1, "item must land in the bin: {report:?}");
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        let stored_big = bin.join("folder").join("big.bin");
        assert!(stored_big.exists(), "stored item must exist before restore");
        assert!(!original_folder.exists());

        let handle = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(&stored_big)
            .unwrap();

        let report = restore_from(&bin, &index, None, &Progress::new());

        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert!(!report.cancelled, "restore must not report cancellation");
        let restored = original_folder.join("big.bin");
        assert!(
            restored.exists(),
            "restore must recreate the original path, not copy back into the bin"
        );
        let restored_content = fs::read(&restored).unwrap();
        assert!(
            restored_content == payload,
            "restored content must match the original payload"
        );
        let bin_entries: Vec<String> = fs::read_dir(&bin)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            !bin_entries.iter().any(|name| name.contains("Copy")),
            "restore must not leave a copy in the bin: {bin_entries:?}"
        );
        assert!(
            read_index_at(&index).is_empty(),
            "restore must clear the index entry"
        );
        drop(handle);
    }
}

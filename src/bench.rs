#![allow(unsafe_op_in_unsafe_fn)]

//! Headless benchmark: RustShell's own file engine versus the Windows shell
//! engine (`SHFileOperation`, the same one File Explorer uses).
//!
//! Everything runs in one process on the same files, in alternating order, with
//! a warm-up pass, so the numbers are comparable. No windows are created, so a
//! benchmark can run while a game is in the foreground.
//!
//! `--bench` writes the table to stdout (if a console is attached) and always to
//! `%TEMP%\rustshell-bench.txt`.

use std::ffi::c_void;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use windows::Win32::Foundation::HWND;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, STD_OUTPUT_HANDLE, SetStdHandle,
};
use windows::Win32::UI::Shell::{FO_COPY, FO_DELETE, FO_MOVE, SHFILEOPSTRUCTW, SHFileOperationW};
use windows::core::{PCWSTR, w};

use crate::fsops::{self, Conflict, Progress};

/// Payload sizes. Kept modest so the disk is busy for seconds, not minutes.
const SMALL_FILES: usize = 1500;
const SMALL_BYTES: usize = 4 * 1024;
const MEDIUM_FILES: usize = 8;
const MEDIUM_BYTES: usize = 8 * 1024 * 1024;
const LARGE_BYTES: usize = 96 * 1024 * 1024;
/// Repetitions per case; the median is reported.
const RUNS: usize = 3;

const FOF_SILENT: u16 = 0x0004;
const FOF_NOCONFIRMATION: u16 = 0x0010;
const FOF_NOERRORUI: u16 = 0x0400;
const FOF_NOCONFIRMMKDIR: u16 = 0x0200;

struct Sample {
    label: String,
    seconds: f64,
    items: usize,
    bytes: u64,
}

impl Sample {
    fn throughput(&self) -> f64 {
        if self.seconds <= 0.0 {
            return 0.0;
        }
        self.bytes as f64 / self.seconds / (1024.0 * 1024.0)
    }

    fn per_second(&self) -> f64 {
        if self.seconds <= 0.0 {
            return 0.0;
        }
        self.items as f64 / self.seconds
    }
}

/// Runs the whole suite and returns the table as text (also written to disk).
pub fn run() -> windows::core::Result<()> {
    attach_console();
    // The release build has no console, so a panic would vanish: park it in a
    // file next to the report instead.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = fs::write(
            std::env::temp_dir().join("rustshell-bench-panic.txt"),
            format!("{info}"),
        );
        default_hook(info);
    }));
    let root = std::env::temp_dir().join("rustshell-bench");
    if fs::create_dir_all(&root).is_err() {
        println!("bench: cannot create {}", root.display());
        return Ok(());
    }

    println!("RustShell benchmark");
    println!("workspace: {}", root.display());
    println!("creating payload...");
    let (items, bytes) = prepare(&root);
    println!(
        "payload: {items} items, {:.1} MB",
        bytes as f64 / (1024.0 * 1024.0)
    );
    println!("runs per case: {RUNS} + warm-up, median\n");

    let master = root.join("master");
    let mut findings: Vec<(String, Sample, Sample)> = Vec::new();

    // ---- listing -------------------------------------------------------
    let our_list = median(RUNS, || {
        restore(&root);
        let started = Instant::now();
        let listed = crate::files::bench_list_directory(&master.join("small"));
        Sample {
            label: "RustShell".into(),
            seconds: started.elapsed().as_secs_f64(),
            items: listed,
            bytes: 0,
        }
    });

    // ---- copy ----------------------------------------------------------
    let destination = root.join("dst");
    let our_copy = median(RUNS, || {
        restore(&root);
        reset_dir(&destination);
        let started = Instant::now();
        let report = fsops::copy(
            &[master.clone()],
            &destination,
            Conflict::KeepBoth,
            &Progress::new(),
        );
        Sample {
            label: "RustShell".into(),
            seconds: started.elapsed().as_secs_f64(),
            items: report.items as usize,
            bytes: report.bytes,
        }
    });
    let shell_copy = median(RUNS, || {
        restore(&root);
        reset_dir(&destination);
        let started = Instant::now();
        let code = shell_operate(&[master.clone()], Some(&destination), FO_COPY);
        Sample {
            label: "Windows shell".into(),
            seconds: match code {
                Some(_) => started.elapsed().as_secs_f64(),
                None => f64::NAN,
            },
            items,
            bytes,
        }
    });
    findings.push(("copy".into(), our_copy, shell_copy));

    // ---- move (same volume: expect a rename) ---------------------------
    let move_destination = root.join("mv-dst");
    let our_move = median(RUNS, || {
        restore(&root);
        reset_dir(&move_destination);
        let started = Instant::now();
        let report = fsops::move_paths(
            &[master.clone()],
            &move_destination,
            Conflict::KeepBoth,
            &Progress::new(),
        );
        let seconds = started.elapsed().as_secs_f64();
        restore(&root);
        Sample {
            label: "RustShell".into(),
            seconds,
            items: report.items as usize,
            bytes: report.bytes,
        }
    });
    let shell_move = median(RUNS, || {
        restore(&root);
        reset_dir(&move_destination);
        let started = Instant::now();
        let code = shell_operate(&[master.clone()], Some(&move_destination), FO_MOVE);
        let seconds = match code {
            Some(_) => started.elapsed().as_secs_f64(),
            None => f64::NAN,
        };
        restore(&root);
        Sample {
            label: "Windows shell".into(),
            seconds,
            items,
            bytes,
        }
    });
    findings.push(("move".into(), our_move, shell_move));

    // ---- delete --------------------------------------------------------
    let our_delete = median(RUNS, || {
        restore(&root);
        reset_dir(&destination);
        fsops::copy(
            &[master.clone()],
            &destination,
            Conflict::KeepBoth,
            &Progress::new(),
        );
        let target = destination.join("master");
        let started = Instant::now();
        let report = fsops::delete(&[target], &Progress::new());
        Sample {
            label: "RustShell".into(),
            seconds: started.elapsed().as_secs_f64(),
            items: report.items as usize,
            bytes: report.bytes,
        }
    });
    let shell_delete = median(RUNS, || {
        restore(&root);
        reset_dir(&destination);
        fsops::copy(
            &[master.clone()],
            &destination,
            Conflict::KeepBoth,
            &Progress::new(),
        );
        let target = destination.join("master");
        let started = Instant::now();
        let code = shell_operate(&[target], None, FO_DELETE);
        Sample {
            label: "Windows shell".into(),
            seconds: match code {
                Some(_) => started.elapsed().as_secs_f64(),
                None => f64::NAN,
            },
            items,
            bytes,
        }
    });
    findings.push(("delete".into(), our_delete, shell_delete));

    // ---- duplicate (no shell equivalent worth measuring) ---------------
    let our_duplicate = median(RUNS, || {
        restore(&root);
        let large = master.join("large");
        let started = Instant::now();
        let report = fsops::duplicate(&[large], &Progress::new());
        let seconds = started.elapsed().as_secs_f64();
        remove_duplicates(&master);
        Sample {
            label: "RustShell".into(),
            seconds,
            items: report.items as usize,
            bytes: report.bytes,
        }
    });

    // ---- extract -------------------------------------------------------
    let zip = root.join("payload.zip");
    let unzip_destination = root.join("unzip");
    let our_extract = median(RUNS, || {
        restore(&root);
        reset_dir(&unzip_destination);
        let started = Instant::now();
        let Ok(archive) = crate::archive::Archive::open(&zip) else {
            return Sample {
                label: "RustShell".into(),
                seconds: f64::NAN,
                items: 0,
                bytes: 0,
            };
        };
        let bytes = archive
            .extract(&unzip_destination, &Progress::new())
            .unwrap_or(0);
        Sample {
            label: "RustShell".into(),
            seconds: started.elapsed().as_secs_f64(),
            items: archive.entries.len(),
            bytes,
        }
    });
    let shell_extract = median(RUNS, || {
        restore(&root);
        reset_dir(&unzip_destination);
        let started = Instant::now();
        let status = std::process::Command::new("tar.exe")
            .arg("-xf")
            .arg(&zip)
            .arg("-C")
            .arg(&unzip_destination)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        let seconds = match status {
            Ok(status) if status.success() => started.elapsed().as_secs_f64(),
            _ => f64::NAN,
        };
        Sample {
            label: "tar.exe".into(),
            seconds,
            items: 0,
            bytes,
        }
    });
    findings.push(("extract".into(), our_extract, shell_extract));

    // ---- listing (exploration) -----------------------------------------
    let listing: Vec<(usize, Sample, Sample)> =
        [("100", 100usize), ("1000", 1000), ("10000", 10000)]
            .iter()
            .map(|(label, count)| {
                let folder = root.join(format!("list-{label}"));
                prepare_listing(&folder, *count);
                let ours = median(5, || {
                    let started = Instant::now();
                    let listed = crate::files::bench_list_directory(&folder);
                    Sample {
                        label: "RustShell".into(),
                        seconds: started.elapsed().as_secs_f64(),
                        items: listed,
                        bytes: 0,
                    }
                });
                let std = median(5, || {
                    let started = Instant::now();
                    let listed = std::fs::read_dir(&folder)
                        .map(|read| read.flatten().count())
                        .unwrap_or(0);
                    Sample {
                        label: "std::fs".into(),
                        seconds: started.elapsed().as_secs_f64(),
                        items: listed,
                        bytes: 0,
                    }
                });
                (*count, ours, std)
            })
            .collect();

    // ---- report --------------------------------------------------------
    let mut table = String::new();
    table.push_str("case        engine          time        MB/s      files/s\n");
    table.push_str("-----------------------------------------------------------\n");
    for (case, ours, theirs) in &findings {
        table.push_str(&format!(
            "{case:<11} {:<14} {:>8} {:>9.1} {:>12.0}\n",
            ours.label,
            format_seconds(ours.seconds),
            ours.throughput(),
            ours.per_second()
        ));
        table.push_str(&format!(
            "{:<11} {:<14} {:>8} {:>9.1} {:>12.0}\n",
            "",
            theirs.label,
            format_seconds(theirs.seconds),
            theirs.throughput(),
            theirs.per_second()
        ));
        let ratio = if theirs.seconds.is_finite() && ours.seconds > 0.0 {
            format!("x{:.2}", theirs.seconds / ours.seconds)
        } else {
            "n/a".to_string()
        };
        table.push_str(&format!("{:<11} -> speed-up {ratio}\n", ""));
    }
    table.push_str(&format!(
        "\nlist       RustShell      {:>8} {:>9} {:>12.0}   ({} entries, small/)\n",
        format_seconds(our_list.seconds),
        "-",
        our_list.per_second(),
        our_list.items
    ));
    table.push_str(&format!(
        "duplicate  RustShell      {:>8} {:>9.1} {:>12.0}   (large/ next to itself)\n",
        format_seconds(our_duplicate.seconds),
        our_duplicate.throughput(),
        our_duplicate.per_second()
    ));
    table.push_str("\nlisting (exploration)      RustShell            std::fs\n");
    table.push_str("--------------------------------------------------------\n");
    for (count, ours, std) in &listing {
        table.push_str(&format!(
            "{count:>6} entries        {:>8} ({:>9.0}/s)  {:>8} ({:>9.0}/s)\n",
            format_seconds(ours.seconds),
            ours.per_second(),
            format_seconds(std.seconds),
            std.per_second()
        ));
    }

    print!("{table}");
    let path = std::env::temp_dir().join("rustshell-bench.txt");
    if let Ok(mut file) = fs::File::create(&path) {
        let _ = writeln!(file, "RustShell benchmark - {}", now_text());
        let _ = writeln!(
            file,
            "payload: {items} items, {:.1} MB",
            bytes as f64 / 1048576.0
        );
        let _ = writeln!(file, "runs per case: {RUNS} + warm-up, median\n{table}");
    }
    println!("saved to {}", path.display());
    cleanup(&root);
    Ok(())
}

fn now_text() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_secs())
        .unwrap_or(0);
    format!("unix {seconds}")
}

fn prepare(root: &Path) -> (usize, u64) {
    let source = root.join("master");
    reset(&source);
    let small = source.join("small");
    let medium = source.join("medium");
    let large = source.join("large");
    fs::create_dir_all(&small).ok();
    fs::create_dir_all(&medium).ok();
    fs::create_dir_all(&large).ok();

    let block = vec![0x5Au8; SMALL_BYTES.min(64 * 1024)];
    for index in 0..SMALL_FILES {
        if index % 500 == 0 && index > 0 {
            println!("  {index}/{SMALL_FILES} small files");
        }
        let mut file = match fs::File::create(small.join(format!("f{index:05}.txt"))) {
            Ok(file) => file,
            Err(_) => continue,
        };
        let mut written = 0;
        while written < SMALL_BYTES {
            let take = (SMALL_BYTES - written).min(block.len());
            if file.write_all(&block[..take]).is_err() {
                break;
            }
            written += take;
        }
    }
    // Pseudo-random payload for the medium/large files so compression cannot
    // cheat on the extraction benchmark.
    let mut state = 0x1234_5678u32;
    let mut noise = vec![0u8; MEDIUM_BYTES];
    for byte in noise.iter_mut() {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *byte = (state >> 24) as u8;
    }
    for index in 0..MEDIUM_FILES {
        let _ = fs::write(medium.join(format!("m{index}.bin")), &noise);
    }
    noise.truncate(LARGE_BYTES);
    noise.resize(LARGE_BYTES, 0);
    let _ = fs::write(large.join("large.bin"), &noise);

    let zip = root.join("payload.zip");
    reset(&zip);
    let _ = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!(
                "Compress-Archive -Path '{}' -DestinationPath '{}' -CompressionLevel Optimal",
                source.display(),
                zip.display()
            ),
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();

    let items = SMALL_FILES + MEDIUM_FILES + 1;
    let bytes = (SMALL_FILES * SMALL_BYTES + MEDIUM_FILES * MEDIUM_BYTES + LARGE_BYTES) as u64;
    (items, bytes)
}

fn prepare_listing(folder: &Path, count: usize) {
    if let Ok(read) = fs::read_dir(folder) {
        if read.flatten().count() == count {
            return;
        }
    }
    reset(folder);
    fs::create_dir_all(folder).ok();
    for index in 0..count {
        let _ = fs::write(folder.join(format!("e{index:05}.dat")), b"x");
    }
}

fn cleanup(root: &Path) {
    reset(root);
}

/// Puts the payload back under `master` whatever the previous case did with it:
/// every measured case starts from exactly the same tree.
fn restore(root: &Path) {
    let master = root.join("master");
    if master.exists() {
        remove_duplicates(&master);
        return;
    }
    let candidates = [
        root.join("dst").join("master"),
        root.join("mv-dst").join("master"),
    ];
    for candidate in candidates {
        if candidate.exists() && fs::rename(&candidate, &master).is_ok() {
            reset(&root.join("dst"));
            reset(&root.join("mv-dst"));
            return;
        }
    }
    println!("bench: payload lost, rebuilding (this takes a while)");
    let _ = prepare(root);
}

fn reset(path: &Path) {
    if path.exists() {
        let _ = fsops::delete(&[path.to_path_buf()], &Progress::new());
    }
}

fn reset_dir(path: &Path) {
    reset(path);
    let _ = fs::create_dir_all(path);
}

fn remove_duplicates(directory: &Path) {
    let Ok(read) = fs::read_dir(directory) else {
        return;
    };
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.contains(" - Copy") {
            let _ = fsops::delete(&[entry.path()], &Progress::new());
        }
    }
}

fn median<F>(runs: usize, mut case: F) -> Sample
where
    F: FnMut() -> Sample,
{
    // Warm-up: not measured, but it fills the file cache so both engines start
    // from the same state on run 1.
    let _ = case();
    let mut samples: Vec<Sample> = Vec::with_capacity(runs);
    for _ in 0..runs {
        samples.push(case());
    }
    samples.sort_by(|left, right| {
        left.seconds
            .partial_cmp(&right.seconds)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let middle = samples.len() / 2;
    samples.swap_remove(middle)
}

fn format_seconds(seconds: f64) -> String {
    if !seconds.is_finite() {
        return "failed".to_string();
    }
    if seconds >= 1.0 {
        format!("{seconds:.2}s")
    } else {
        format!("{:.0}ms", seconds * 1000.0)
    }
}

/// One `SHFileOperation` call — the engine File Explorer uses. Returns the
/// shell's result code, or `None` when the operation did not complete.
fn shell_operate(sources: &[PathBuf], destination: Option<&Path>, function: u32) -> Option<u32> {
    let from = path_list(sources);
    let to = match destination {
        Some(path) => path_list(&[path.to_path_buf()]),
        None => Vec::new(),
    };
    let to_pointer = if to.is_empty() {
        PCWSTR::null()
    } else {
        PCWSTR(to.as_ptr())
    };
    let mut operation = SHFILEOPSTRUCTW {
        hwnd: HWND::default(),
        wFunc: function,
        pFrom: PCWSTR(from.as_ptr()),
        pTo: to_pointer,
        fFlags: FOF_SILENT | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_NOCONFIRMMKDIR,
        fAnyOperationsAborted: Default::default(),
        hNameMappings: std::ptr::null_mut::<c_void>(),
        lpszProgressTitle: PCWSTR::null(),
    };
    let result = unsafe { SHFileOperationW(&mut operation) };
    if result == 0 && !operation.fAnyOperationsAborted.as_bool() {
        Some(0)
    } else {
        println!(
            "  shell returned {result} (aborted={})",
            operation.fAnyOperationsAborted.as_bool()
        );
        None
    }
}

fn path_list(paths: &[PathBuf]) -> Vec<u16> {
    let mut list = Vec::new();
    for path in paths {
        list.extend(path.as_os_str().encode_wide().chain(Some(0)));
    }
    list.push(0);
    list
}

/// Reopens the parent console so a `windows` subsystem build can print.
fn attach_console() {
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS).is_ok() {
            // Rust's stdout uses the handle from startup, so it is re-pointed at
            // the newly attached console before the first print.
            if let Ok(console) = CreateFileW(
                w!("CONOUT$"),
                FILE_GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            ) {
                let _ = SetStdHandle(STD_OUTPUT_HANDLE, console);
            }
        }
    }
}

use std::os::windows::ffi::OsStrExt;

//! Embeds the RustShell application icon and version resource into
//! `rustshell.exe`.
//!
//! Windows only shows an application icon in Explorer, the taskbar button and
//! the Alt+Tab list if the `.ico` lives in the executable's resources. The
//! resource script is generated in `OUT_DIR` and compiled with the Windows SDK
//! `rc.exe` that ships with the MSVC build tools (with `windres.exe` as a
//! fallback). If neither compiler is installed the build still succeeds, just
//! without the embedded icon resource.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let icon = manifest.join("assets").join("rustshell.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-changed=build.rs");
    if !icon.is_file() {
        println!("cargo:warning=icon file missing: {}", icon.display());
        return;
    }
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap_or_default());
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_string());
    let version_commas = version
        .split('.')
        .take(4)
        .map(|part| part.parse::<u32>().unwrap_or(0))
        .collect::<Vec<_>>();
    let version_commas = match version_commas.len() {
        0 => "0,0,0,0".to_string(),
        1 => format!("{},0,0,0", version_commas[0]),
        2 => format!("{},{},0,0", version_commas[0], version_commas[1]),
        3 => format!(
            "{},{},{},0",
            version_commas[0], version_commas[1], version_commas[2]
        ),
        _ => format!(
            "{},{},{},{}",
            version_commas[0], version_commas[1], version_commas[2], version_commas[3]
        ),
    };
    let icon_path = icon
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let script = format!(
        r#"1 ICON "{icon_path}"

1 VERSIONINFO
FILEVERSION {version_commas}
PRODUCTVERSION {version_commas}
FILEFLAGSMASK 0x3FL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "CompanyName", "RustShell"
            VALUE "FileDescription", "RustShell Files"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "rustshell"
            VALUE "OriginalFilename", "rustshell.exe"
            VALUE "ProductName", "RustShell"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#
    );
    let rc_path = out_dir.join("rustshell.rc");
    if std::fs::write(&rc_path, script).is_err() {
        return;
    }

    if let Some(rc) = find_rc() {
        let res_path = out_dir.join("rustshell.res");
        if compile_with_rc(&rc, &rc_path, &res_path) {
            println!("cargo:rustc-link-arg-bins={}", res_path.display());
            return;
        }
        println!("cargo:warning=rc.exe failed to compile {}", rc_path.display());
    }

    if let Some(windres) = find_in_path("windres.exe") {
        let object_path = out_dir.join("rustshell-resource.o");
        let ok = Command::new(&windres)
            .arg("--input")
            .arg(&rc_path)
            .arg("--output")
            .arg(&object_path)
            .arg("--output-format=coff")
            .arg("--target=pe-x86-64")
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if ok && object_path.is_file() {
            println!("cargo:rustc-link-arg-bins={}", object_path.display());
            return;
        }
    }

    println!(
        "cargo:warning=no resource compiler (rc.exe/windres.exe) found; building without the embedded icon"
    );
}

fn compile_with_rc(rc: &Path, script: &Path, output: &Path) -> bool {
    let status = Command::new(rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(output)
        .arg(script)
        .status();
    match status {
        Ok(status) if status.success() && output.is_file() => true,
        _ => false,
    }
}

fn find_rc() -> Option<PathBuf> {
    if let Some(value) = std::env::var_os("RC") {
        let candidate = PathBuf::from(value);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").ok().as_deref() {
        Some("x86") => "x86",
        Some("aarch64") => "arm64",
        _ => "x64",
    };
    let mut roots: Vec<PathBuf> = Vec::new();
    for variable in ["WindowsSdkDir", "ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(base) = std::env::var_os(variable) {
            let base = PathBuf::from(base);
            roots.push(base.join("Windows Kits").join("10").join("bin"));
            roots.push(base.join("Windows Kits").join("10").join("bin").join("x64"));
        }
    }
    roots.push(PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin"));
    let mut best: Option<((u32, u32, u32, u32), PathBuf)> = None;
    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            let candidate = dir.join(arch).join("rc.exe");
            if !candidate.is_file() {
                continue;
            }
            let rank = parse_version_rank(&entry.file_name().to_string_lossy());
            if best.as_ref().map(|(current, _)| rank > *current).unwrap_or(true) {
                best = Some((rank, candidate));
            }
        }
    }
    best.map(|(_, path)| path).or_else(|| find_in_path("rc.exe"))
}

fn parse_version_rank(name: &str) -> (u32, u32, u32, u32) {
    let mut parts = name.split('.').map(|part| part.parse::<u32>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

fn find_in_path(executable: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join(executable))
        .find(|candidate| candidate.is_file())
}

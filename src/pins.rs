//! Persisted Start Menu content: pinned tiles and recently launched apps.
//!
//! Stored as a tab separated file in `%APPDATA%\RustShell\apps.tsv` so the
//! format stays readable and diffable. Parsing and rendering are pure
//! functions, which keeps them unit testable.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_RECENT: usize = 12;
/// v2 adds the built-in RustShell Files taskbar pin (migrated once from v1).
const HEADER: &str = "rustshell-apps\t2";
const RUSTSHELL_PIN_NAME: &str = "RustShell Files";

/// Full path of the running `rustshell.exe`. The built-in taskbar pin and the
/// "is this our own app?" checks use it.
pub fn own_executable() -> String {
    std::env::current_exe()
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// True when `path` points at the running shell. Launching such a pin opens
/// the file manager inside this process instead of spawning a second taskbar.
pub fn is_own_executable(path: &str) -> bool {
    let own = own_executable();
    !own.is_empty() && own.eq_ignore_ascii_case(path)
}

fn own_pin(exe: &str) -> Entry {
    Entry {
        name: RUSTSHELL_PIN_NAME.to_string(),
        path: exe.to_string(),
        launches: 1,
        last_used: 0,
    }
}

/// Bumped on every write so the taskbar can reload pins changed by the Start
/// menu (and vice versa) without polling the file.
static REVISION: AtomicU64 = AtomicU64::new(0);

/// Monotonic revision of the on-disk store.
pub fn revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}

/// True when two app paths denote the same application.
///
/// System32 holds forwarders (`notepad.exe`) for packaged apps whose real image
/// lives under `WindowsApps`; Windows merges them through the package identity,
/// we fall back to the equal file name on either side.
pub fn same_app(a: &str, b: &str) -> bool {
    if a.eq_ignore_ascii_case(b) {
        return true;
    }
    let name = |path: &str| {
        std::path::Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    let left = name(a);
    if left.is_empty() || left != name(b) {
        return false;
    }
    let packaged = |path: &str| path.to_lowercase().contains("\\windowsapps\\");
    let forwarder = |path: &str| path.to_lowercase().contains("\\windows\\system32\\");
    (packaged(a) && forwarder(b)) || (packaged(b) && forwarder(a))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub launches: u32,
    pub last_used: u64,
}

impl Entry {
    fn new(name: &str, path: &str) -> Self {
        Self {
            name: sanitize(name),
            path: sanitize(path),
            launches: 1,
            last_used: 0,
        }
    }

    pub(crate) fn key(&self) -> String {
        self.path.to_lowercase()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pins {
    pub pinned: Vec<Entry>,
    pub recent: Vec<Entry>,
    /// Apps pinned to the taskbar, in bar order.
    pub taskbar: Vec<Entry>,
}

/// Names written by older builds in Polish; the store keeps the user's pins,
/// so the display name is translated on load instead of resetting them.
pub fn localize(name: &str) -> String {
    match name {
        "Eksplorator plików" => "File Explorer".to_string(),
        "Notatnik" => "Notepad".to_string(),
        "Kalkulator" => "Calculator".to_string(),
        "Menedżer zadań" => "Task Manager".to_string(),
        "Ustawienia" => "Settings".to_string(),
        "Wiersz polecenia" => "Command Prompt".to_string(),
        "Wiersz polecenia (Administrator)" => "Command Prompt (Admin)".to_string(),
        "Panel sterowania" => "Control Panel".to_string(),
        "Menedżer urządzeń" => "Device Manager".to_string(),
        "Zarządzanie komputerem" => "Computer Management".to_string(),
        other => other.to_string(),
    }
}

fn sanitize(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character == '\t' || character == '\n' || character == '\r' {
                ' '
            } else {
                character
            }
        })
        .collect()
}

pub fn store_path() -> PathBuf {
    let base = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    base.join("RustShell").join("apps.tsv")
}

/// Well known launchers that exist on this machine.
pub fn defaults() -> Vec<Entry> {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string());
    let system32 = format!("{windir}\\System32");
    let candidates = [
        ("File Explorer", format!("{windir}\\explorer.exe")),
        ("Terminal", format!("{system32}\\WindowsTerminal.exe")),
        ("Notepad", format!("{system32}\\notepad.exe")),
        ("Calculator", format!("{system32}\\calc.exe")),
        ("Task Manager", format!("{system32}\\Taskmgr.exe")),
        ("Settings", "ms-settings:".to_string()),
        ("Panel sterowania", "control.exe".to_string()),
        ("Command Prompt", format!("{system32}\\cmd.exe")),
    ];

    let mut entries = Vec::new();
    for (name, path) in candidates {
        if path.starts_with("ms-") || PathBuf::from(&path).exists() {
            entries.push(Entry::new(name, &path));
        }
        if entries.len() == 6 {
            break;
        }
    }
    entries
}

impl Pins {
    pub fn load() -> Self {
        let own = own_executable();
        match std::fs::read_to_string(store_path()) {
            Ok(text) => {
                let (pins, write) = Self::migrate(&text, &own);
                if write {
                    pins.save();
                }
                pins
            }
            Err(_) => Self::seeded_with(&own),
        }
    }

    /// Parses a store and upgrades old files once: v2 adds the "RustShell Files"
    /// taskbar pin so the shell's own app is visible on the bar right away.
    /// A v2 file is never rewritten, so unpinning it sticks across restarts.
    fn migrate(text: &str, own_exe: &str) -> (Self, bool) {
        let legacy = !text.starts_with(HEADER);
        let mut pins = Self::parse(text);
        if pins.pinned.is_empty() && pins.recent.is_empty() && pins.taskbar.is_empty() {
            pins = Self::seeded_with(own_exe);
        }
        if legacy {
            if !own_exe.is_empty() && !pins.is_taskbar_pinned(own_exe) {
                pins.taskbar.insert(0, own_pin(own_exe));
            }
            return (pins, true);
        }
        (pins, false)
    }

    fn seeded_with(own_exe: &str) -> Self {
        let mut taskbar = Vec::new();
        if !own_exe.is_empty() {
            taskbar.push(own_pin(own_exe));
        }
        Self {
            pinned: defaults(),
            recent: Vec::new(),
            taskbar,
        }
    }

    pub fn parse(text: &str) -> Self {
        let mut pins = Self::default();
        for line in text.lines() {
            let mut fields = line.split('\t');
            let kind = fields.next().unwrap_or_default();
            let name = fields.next().unwrap_or_default();
            let path = fields.next().unwrap_or_default();
            if path.is_empty() {
                continue;
            }
            match kind {
                "P" => pins.pinned.push(Entry {
                    name: localize(name),
                    path: path.to_string(),
                    launches: 0,
                    last_used: 0,
                }),
                "T" => pins.taskbar.push(Entry {
                    name: localize(name),
                    path: path.to_string(),
                    launches: 1,
                    last_used: 0,
                }),
                "R" => {
                    let launches = fields
                        .next()
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(1);
                    let last_used = fields
                        .next()
                        .and_then(|value| value.parse().ok())
                        .unwrap_or(0);
                    pins.recent.push(Entry {
                        name: name.to_string(),
                        path: path.to_string(),
                        launches,
                        last_used,
                    });
                }
                _ => {}
            }
        }
        pins.recent.sort_by(|left, right| {
            right
                .last_used
                .cmp(&left.last_used)
                .then(right.launches.cmp(&left.launches))
        });
        pins.recent.truncate(MAX_RECENT);
        pins
    }

    pub fn render(&self) -> String {
        let mut text = String::with_capacity(256);
        text.push_str(HEADER);
        text.push('\n');
        for entry in &self.pinned {
            text.push_str(&format!("P\t{}\t{}\n", entry.name, entry.path));
        }
        for entry in &self.recent {
            text.push_str(&format!(
                "R\t{}\t{}\t{}\t{}\n",
                entry.name, entry.path, entry.launches, entry.last_used
            ));
        }
        for entry in &self.taskbar {
            text.push_str(&format!("T\t{}\t{}\n", entry.name, entry.path));
        }
        text
    }

    pub fn save(&self) {
        // Unit tests exercise pin/unpin/record and must not touch user state.
        if cfg!(test) {
            return;
        }
        let path = store_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::write(&path, self.render()).is_err() {
            crate::trace::line(&format!("pins: cannot write {}", path.display()));
        }
        REVISION.fetch_add(1, Ordering::Relaxed);
    }

    pub fn is_taskbar_pinned(&self, path: &str) -> bool {
        self.taskbar.iter().any(|entry| same_app(&entry.path, path))
    }

    /// Pins an app to the taskbar. Returns false when it was already pinned.
    pub fn pin_taskbar(&mut self, name: &str, path: &str) -> bool {
        if self.is_taskbar_pinned(path) {
            return false;
        }
        self.taskbar.push(Entry::new(name, path));
        self.save();
        true
    }

    pub fn unpin_taskbar(&mut self, path: &str) -> bool {
        let before = self.taskbar.len();
        self.taskbar.retain(|entry| !same_app(&entry.path, path));
        let changed = self.taskbar.len() != before;
        if changed {
            self.save();
        }
        changed
    }

    /// Replaces the taskbar order (used after dragging buttons around).
    pub fn set_taskbar_order(&mut self, paths: &[String]) {
        let mut ordered = Vec::with_capacity(self.taskbar.len());
        for path in paths {
            let key = path.to_lowercase();
            if let Some(entry) = self.taskbar.iter().find(|entry| entry.key() == key) {
                ordered.push(entry.clone());
            }
        }
        for entry in &self.taskbar {
            if !ordered.iter().any(|kept| kept.key() == entry.key()) {
                ordered.push(entry.clone());
            }
        }
        self.taskbar = ordered;
        self.save();
    }

    pub fn is_pinned(&self, path: &str) -> bool {
        let key = path.to_lowercase();
        self.pinned.iter().any(|entry| entry.key() == key)
    }

    /// Returns true when the entry actually got pinned (i.e. was new).
    pub fn pin(&mut self, name: &str, path: &str) -> bool {
        if self.is_pinned(path) {
            return false;
        }
        self.pinned.push(Entry::new(name, path));
        if self.pinned.len() > 8 {
            self.pinned.truncate(8);
        }
        self.save();
        true
    }

    pub fn unpin(&mut self, path: &str) -> bool {
        let key = path.to_lowercase();
        let before = self.pinned.len();
        self.pinned.retain(|entry| entry.key() != key);
        let changed = self.pinned.len() != before;
        if changed {
            self.save();
        }
        changed
    }

    pub fn record(&mut self, name: &str, path: &str, now: u64) {
        let key = path.to_lowercase();
        if let Some(entry) = self.recent.iter_mut().find(|entry| entry.key() == key) {
            entry.launches = entry.launches.saturating_add(1);
            entry.last_used = now;
            entry.name = sanitize(name);
        } else {
            let mut entry = Entry::new(name, path);
            entry.last_used = now;
            self.recent.push(entry);
        }
        self.recent.sort_by(|left, right| {
            right
                .last_used
                .cmp(&left.last_used)
                .then(right.launches.cmp(&left.launches))
        });
        self.recent.truncate(MAX_RECENT);
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_pins_and_recent() {
        let mut pins = Pins::default();
        pins.pin("Notepad", "C:\\Windows\\System32\\notepad.exe");
        pins.pin("Calculator", "C:\\Windows\\System32\\calc.exe");
        pins.record("Notepad", "C:\\Windows\\System32\\notepad.exe", 100);

        let text = pins.render();
        let restored = Pins::parse(&text);
        assert_eq!(restored.pinned.len(), 2);
        assert_eq!(restored.recent.len(), 1);
        assert_eq!(restored.recent[0].name, "Notepad");
        assert_eq!(restored.recent[0].launches, 1);
        assert_eq!(restored.recent[0].last_used, 100);
        assert!(restored.is_pinned("c:\\windows\\system32\\NOTEPAD.exe"));

        pins.record("Notepad", "C:\\Windows\\System32\\notepad.exe", 101);
        assert_eq!(pins.recent[0].launches, 2);
        assert_eq!(pins.recent[0].last_used, 101);
    }

    #[test]
    fn pinning_is_idempotent_and_unpin_works() {
        let mut pins = Pins {
            pinned: Vec::new(),
            recent: Vec::new(),
            taskbar: Vec::new(),
        };
        assert!(pins.pin("A", "c:\\a.exe"));
        assert!(!pins.pin("A", "C:\\A.EXE"));
        assert_eq!(pins.pinned.len(), 1);
        assert!(pins.unpin("c:\\a.exe"));
        assert!(pins.pinned.is_empty());
        assert!(!pins.unpin("c:\\a.exe"));
    }

    #[test]
    fn recent_keeps_newest_first_and_is_capped() {
        let mut pins = Pins::default();
        for index in 0..(MAX_RECENT + 5) {
            pins.record(
                &format!("App {index}"),
                &format!("c:\\app{index}.exe"),
                index as u64,
            );
        }
        assert_eq!(pins.recent.len(), MAX_RECENT);
        assert_eq!(pins.recent[0].name, format!("App {}", MAX_RECENT + 4));
        assert_eq!(pins.recent[0].launches, 1);

        pins.record("App 16", "c:\\app16.exe", 999);
        assert_eq!(pins.recent[0].path, "c:\\app16.exe");
        assert_eq!(pins.recent[0].launches, 2);
    }

    #[test]
    fn taskbar_pins_round_trip_in_order() {
        let mut pins = Pins::default();
        pins.taskbar.clear();
        assert!(pins.pin_taskbar("A", "C:\\\\A.exe"));
        assert!(pins.pin_taskbar("B", "C:\\\\B.exe"));
        assert!(!pins.pin_taskbar("A", "c:\\\\a.exe"));
        assert!(pins.is_taskbar_pinned("c:\\\\a.EXE"));

        let restored = Pins::parse(&pins.render());
        assert_eq!(restored.taskbar.len(), 2);
        assert_eq!(restored.taskbar[0].path, "C:\\\\A.exe");

        let order = vec![
            "c:\\\\b.exe".to_string(),
            "c:\\\\a.exe".to_string(),
            "c:\\\\gone.exe".to_string(),
        ];
        let mut restored = restored;
        restored.set_taskbar_order(&order);
        assert_eq!(restored.taskbar[0].path, "C:\\\\B.exe");
        assert_eq!(restored.taskbar[1].path, "C:\\\\A.exe");

        assert!(restored.unpin_taskbar("c:\\\\b.exe"));
        assert_eq!(restored.taskbar.len(), 1);
        assert!(
            restored.pinned.is_empty(),
            "taskbar pins must not touch start pins"
        );
    }

    #[test]
    fn localizes_names_written_by_older_builds() {
        assert_eq!(localize("Eksplorator plików"), "File Explorer");
        assert_eq!(localize("Notatnik"), "Notepad");
        assert_eq!(localize("Firefox"), "Firefox");
        let pins = Pins::parse("P\tKalkulator\tc:\\\\calc.exe\n");
        assert_eq!(pins.pinned[0].name, "Calculator");
    }

    #[test]
    fn packaged_payload_matches_its_forwarder() {
        let payload = "c:\\program files\\windowsapps\\microsoft.windowsnotepad_1_x64__8wekyb3d8bbwe\\notepad\\notepad.exe";
        assert!(same_app(payload, "C:\\WINDOWS\\System32\\notepad.exe"));
        assert!(same_app("C:\\A\\App.exe", "c:\\a\\app.exe"));
        assert!(!same_app("C:\\A\\app.exe", "C:\\B\\other.exe"));
        assert!(!same_app(payload, "c:\\tools\\notepad.exe"));
    }

    #[test]
    fn sanitizes_tabs_in_names() {
        let pins = Pins::parse("P\tZly\tname\tc:\\x.exe\n");
        assert_eq!(pins.pinned[0].name, "Zly");
        assert_eq!(pins.pinned[0].path, "name");
    }

    #[test]
    fn migrates_legacy_store_with_own_taskbar_pin() {
        let legacy = "rustshell-apps\t1\nP\tNotepad\tc:\\notepad.exe\n";
        let own = "c:\\apps\\rustshell.exe";
        let (pins, write) = Pins::migrate(legacy, own);
        assert!(write, "legacy store must be rewritten once");
        assert_eq!(pins.taskbar.len(), 1);
        assert_eq!(pins.taskbar[0].name, "RustShell Files");
        assert_eq!(pins.taskbar[0].path, own);
        assert!(pins.is_taskbar_pinned("C:\\Apps\\RustShell.exe"));

        let current = pins.render();
        let (again, write_again) = Pins::migrate(&current, own);
        assert!(!write_again, "v2 stores are not migrated again");
        assert_eq!(again.taskbar.len(), 1);

        let unpinned = format!("{HEADER}\nP\tNotepad\tc:\\notepad.exe\n");
        let (after, write_after) = Pins::migrate(&unpinned, own);
        assert!(!write_after);
        assert!(
            after.taskbar.is_empty(),
            "unpinning the built-in pin must stick"
        );
    }

    #[test]
    fn fresh_store_pins_rustshell_files_on_the_taskbar() {
        let pins = Pins::seeded_with("c:\\apps\\rustshell.exe");
        assert_eq!(pins.taskbar.len(), 1);
        assert_eq!(pins.taskbar[0].name, "RustShell Files");
        let empty = Pins::seeded_with("");
        assert!(empty.taskbar.is_empty());
    }
}

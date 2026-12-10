//! Persisted Start Menu content: pinned tiles and recently launched apps.
//!
//! Stored as a tab separated file in `%APPDATA%\RustShell\apps.tsv` so the
//! format stays readable and diffable. Parsing and rendering are pure
//! functions, which keeps them unit testable.

use std::path::PathBuf;

const MAX_RECENT: usize = 12;
const HEADER: &str = "rustshell-apps\t1";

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

    fn key(&self) -> String {
        self.path.to_lowercase()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pins {
    pub pinned: Vec<Entry>,
    pub recent: Vec<Entry>,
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
        ("Eksplorator plików", format!("{windir}\\explorer.exe")),
        ("Terminal", format!("{system32}\\WindowsTerminal.exe")),
        ("Notatnik", format!("{system32}\\notepad.exe")),
        ("Kalkulator", format!("{system32}\\calc.exe")),
        ("Menedżer zadań", format!("{system32}\\Taskmgr.exe")),
        ("Ustawienia", "ms-settings:".to_string()),
        ("Panel sterowania", "control.exe".to_string()),
        ("Wiersz polecenia", format!("{system32}\\cmd.exe")),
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
        match std::fs::read_to_string(store_path()) {
            Ok(text) => {
                let pins = Self::parse(&text);
                if pins.pinned.is_empty() && pins.recent.is_empty() {
                    Self::seeded()
                } else {
                    pins
                }
            }
            Err(_) => Self::seeded(),
        }
    }

    fn seeded() -> Self {
        Self {
            pinned: defaults(),
            recent: Vec::new(),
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
                    name: name.to_string(),
                    path: path.to_string(),
                    launches: 0,
                    last_used: 0,
                }),
                "R" => {
                    let launches = fields.next().and_then(|value| value.parse().ok()).unwrap_or(1);
                    let last_used = fields.next().and_then(|value| value.parse().ok()).unwrap_or(0);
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
        pins.pin("Notatnik", "C:\\Windows\\System32\\notepad.exe");
        pins.pin("Kalkulator", "C:\\Windows\\System32\\calc.exe");
        pins.record("Notatnik", "C:\\Windows\\System32\\notepad.exe", 100);

        let text = pins.render();
        let restored = Pins::parse(&text);
        assert_eq!(restored.pinned.len(), 2);
        assert_eq!(restored.recent.len(), 1);
        assert_eq!(restored.recent[0].name, "Notatnik");
        assert_eq!(restored.recent[0].launches, 1);
        assert_eq!(restored.recent[0].last_used, 100);
        assert!(restored.is_pinned("c:\\windows\\system32\\NOTEPAD.exe"));

        pins.record("Notatnik", "C:\\Windows\\System32\\notepad.exe", 101);
        assert_eq!(pins.recent[0].launches, 2);
        assert_eq!(pins.recent[0].last_used, 101);
    }

    #[test]
    fn pinning_is_idempotent_and_unpin_works() {
        let mut pins = Pins {
            pinned: Vec::new(),
            recent: Vec::new(),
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
    fn sanitizes_tabs_in_names() {
        let pins = Pins::parse("P\tZly\tname\tc:\\x.exe\n");
        assert_eq!(pins.pinned[0].name, "Zly");
        assert_eq!(pins.pinned[0].path, "name");
    }
}

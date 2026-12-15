# RustShell — zasady wspólne

- Projekt: RustShell — natywna powłoka Windows 11 w Rust (edition 2024, `rust-version = "1.85"`, Windows API przez `windows` / `windows-core`).
- Kod, identyfikatory i commity po angielsku; dokumentacja może być po polsku. Commity w stylu Conventional Commits (`fix:`, `test:`, `refactor:`, `perf:`, `docs:`, `chore:`).
- Nie dodawaj zależności ani nie zmieniaj `Cargo.toml` / `Cargo.lock` bez wyraźnej zgody użytkownika.
- W automatycznej pętli zabronione jest: uruchamianie `rustshell.exe --replace`, zabijanie `explorer.exe`, zmiany rejestru (`--register*`, `--unregister`), uruchamianie `tools/install-autostart.ps1`, hooki globalne, operacje sieciowe oraz manipulowanie prawdziwym paskiem/pulpitem.
- Bramka jakości po zmianie: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build`. Liczą się wyłącznie nowe błędy/ostrzeżenia względem baseline zapisanego w iteracji 0.
- Jedna iteracja = jedna logiczna zmiana (maks. ~5 plików produkcyjnych i ~300 linii netto diffu). Bez przypadkowych reformatów całych plików.
- Stan pętli żyje wyłącznie w `.agent-loop/` (`state.json`, `backlog.md`, `journal.md`, `STOP`, `lock`). Katalogu nie commitujemy.
- Zawsze sprawdzaj `git status --short`. Nie ruszaj niezacommitowanych zmian użytkownika. Nie używaj `git stash`, `git reset --hard` ani `git clean`. Pracuj wyłącznie na gałęzi pętli (`agent/improvement-loop`); bez `push`, PR i merge.
- Fraza „koniec roboty na dzisiaj” (w dowolnym przypadku, z interpunkcją i dodatkowym tekstem) oznacza natychmiastowy stop: zapisz `status: "stopped"`, utwórz `.agent-loop/STOP`, dopisz wpis do `journal.md` i zakończ turę bez wywoływania subagentów.

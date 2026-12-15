# RustShell — zasady wspólne

- Projekt: RustShell — natywna powłoka Windows 11 w Rust (edition 2024, `rust-version = "1.85"`, Windows API przez `windows` / `windows-core`).
- Kod, identyfikatory i commity po angielsku; dokumentacja może być po polsku. Commity w stylu Conventional Commits (`fix:`, `test:`, `refactor:`, `perf:`, `docs:`, `chore:`).
- Nie dodawaj zależności ani nie zmieniaj `Cargo.toml` / `Cargo.lock` bez wyraźnej zgody użytkownika.
- W automatycznej pętli zabronione jest: uruchamianie `rustshell.exe --replace`, zabijanie `explorer.exe`, zmiany rejestru (`--register*`, `--unregister`), uruchamianie `tools/install-autostart.ps1`, hooki globalne, operacje sieciowe oraz manipulowanie prawdziwym paskiem/pulpitem.
- Bramka jakości po zmianie: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build`. Liczą się wyłącznie nowe błędy/ostrzeżenia względem baseline zapisanego w iteracji 0.
- Jedna iteracja = jedna logiczna zmiana (maks. ~5 plików produkcyjnych i ~300 linii netto diffu). Bez przypadkowych reformatów całych plików.
- Stan pętli żyje wyłącznie w `.agent-loop/` (`state.json`, `activity.json`, `backlog.md`, `journal.md`, `STOP`, `lock`). Katalogu nie commitujemy.
- Tryb autopilot: polecenia „autopilot”, „uruchom pętlę” lub wywołanie przez automację oznaczają tryb ciągły — Loop Director wykonuje iterację za iteracją w tej samej turze, bez kończenia tury po pojedynczej iteracji, dopóki nie pojawi się STOP, `status: "blocked"` lub `status: "idle"`.
- Postęp subagentów zapisuj wyłącznie przez `tools/agent-loop.ps1` (`agent-start`, `progress`, `agent-end`, `phase`, `event`); dashboard **RustShell Loop** czyta `.agent-loop/activity.json`. Nie edytuj `activity.json` ręcznie.
- Zawsze sprawdzaj `git status --short`. Nie ruszaj niezacommitowanych zmian użytkownika. Nie używaj `git stash`, `git reset --hard` ani `git clean`. Pracuj wyłącznie na gałęzi pętli (`agent/improvement-loop`); bez `push`, PR i merge.
- Stop: fraza „koniec roboty na dzisiaj” (w dowolnym przypadku, z interpunkcją i dodatkowym tekstem), plik `.agent-loop/STOP`, `state.status == "stopped"` albo przycisk „Zatrzymaj pętlę” w dashboardzie oznaczają natychmiastowy stop: zapisz `status: "stopped"`, upewnij się, że `.agent-loop/STOP` istnieje, dopisz wpis do `journal.md`, zwolnij lock i zakończ turę bez wywoływania subagentów.

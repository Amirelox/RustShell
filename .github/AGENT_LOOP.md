# Pętla ciągłego doskonalenia — jak uruchomić

## Agenty

- **Loop Director** (`.github/agents/loop-director.agent.md`) — orkiestrator; wybierz go w czacie (harness **Copilot**) i pisz „dalej” / „następna iteracja”.
- **Architect**, **Bug Auditor**, **Performance Analyst**, **Tester**, **Refactorer**, **Reviewer** — pomocnicy wywoływani jako subagenci przez Loop Director (`user-invocable: false`).

## Stan pętli

Stan, backlog i journal żyją w `.agent-loop/` (katalog jest w `.gitignore`, nigdy nie trafia do commita):

- `state.json` — status, numer iteracji, aktywna gałąź, baseline;
- `backlog.md` — karty zadań (`T-001`, ...);
- `journal.md` — historia iteracji;
- `STOP` — sentinel zatrzymania;
- `lock` — blokada równoległych iteracji.

## Tryb ręczny

1. Otwórz czat w VS Code z harnessem **Copilot** i wybierz agenta **Loop Director**.
2. Pierwsza tura (iteracja 0): baseline + audyt startowy + backlog, bez zmian w kodzie.
3. Kolejne tury: napisz „dalej” — Director wykona dokładnie jedną iterację i zakończy turę raportem.
4. Stop: wpisz **„koniec roboty na dzisiaj”** — Director zapisze `status: "stopped"`, utworzy `.agent-loop/STOP` i zakończy bez wywoływania subagentów.
5. Wznowienie: wpisz „wznów pętlę” — Director usunie `STOP` i ustawi `status: "running"`.

## Tryb ciągły (lokalna automacja)

1. Otwórz **Agents window → Automations → Create Manually**.
2. **Run in the Cloud:** wyłączone; **Workspace:** ten projekt; **Agent:** `Loop Director`.
3. Prompt automacji (nie zawieraj w nim dosłownej frazy stop):

```text
Wykonaj dokładnie jedną iterację pętli doskonalenia RustShell zgodnie z instrukcjami Loop Director.
Najpierw sprawdź `.agent-loop/STOP` oraz `state.status`. Jeśli pętla jest zatrzymana, zablokowana lub nie ma zadań, zakończ bez żadnych działań i bez wywoływania subagentów.
W przeciwnym razie wybierz jedno zadanie z backlogu, wdróż, zweryfikuj, zrecenzuj, zacommituj wyłącznie zaakceptowaną zmianę i zaktualizuj stan oraz journal.
```

4. **Trigger:** lokalny Cron, np. `*/10 * * * *`.
5. **Isolation:** nie wybieraj nowego worktree na każdy przebieg — stan `.agent-loop/` musi zostać w tym samym folderze.
6. Najpierw użyj **Run now** i ręcznie sprawdź przebieg (tool calls, diff, commit), zanim włączysz harmonogram.
7. Zatrzymanie: wpisz frazę stop w czacie Loop Director (kolejne przebiegi odczytają `.agent-loop/STOP`), dodatkowo wyłącz/pauzuj automację w widoku **Automations**.

## Zasady bezpieczeństwa

- Praca wyłącznie na gałęzi `agent/improvement-loop`; nigdy na `main`.
- Bez `rustshell.exe --replace`, bez zmian rejestru, bez dotykania `explorer.exe`.
- Bramka: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build` — liczą się tylko nowe problemy względem baseline.
- Jedna iteracja = jedna logiczna zmiana (maks. ~5 plików produkcyjnych, ~300 linii netto diffu).
- Maks. 2 rundy naprawcze na zadanie; po 3 blokadach z rzędu pętla zatrzymuje się ze statusem `blocked`.

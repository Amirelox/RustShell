# Pętla ciągłego doskonalenia — jak uruchomić

## Agenty

- **Loop Director** (`.github/agents/loop-director.agent.md`) — orkiestrator. W czacie (harness **Copilot**) wybierz tego agenta i wpisz **„autopilot”** / **„uruchom pętlę”** (tryb ciągły) albo **„dalej”** / **„następna iteracja”** (jedna iteracja).
- **Architect**, **Bug Auditor**, **Performance Analyst**, **Tester**, **Refactorer**, **Reviewer** — pomocnicy wywoływani jako subagenci przez Loop Director (`user-invocable: false`).

## Stan pętli

Stan, backlog, journal i aktywność subagentów żyją w `.agent-loop/` (katalog jest w `.gitignore`, nigdy nie trafia do commita):

- `state.json` — status, tryb (`continuous`/`single`), numer iteracji, aktywna gałąź, heartbeat, baseline;
- `activity.json` — bieżąca faza Loop Directora, aktywni i zakończeni subagenci, ostatnie zdarzenia (dla dashboardu);
- `backlog.md` — karty zadań (`T-001`, ...);
- `journal.md` — historia iteracji;
- `STOP` — sentinel zatrzymania;
- `lock` — blokada równoległych iteracji (heartbeat aktualizowany przez skrypt; lock starszy niż 10 min jest przejmowany).

## Tryb ciągły (autopilot)

Loop Director w trybie ciągłym wykonuje **iterację za iteracją w tej samej turze, bez przerw i bez kończenia tury po pojedynczej iteracji**, dopóki pętla nie zostanie zatrzymana.

1. Otwórz czat w VS Code z agentem **Loop Director**.
2. Wpisz **„autopilot”**, **„uruchom pętlę”** lub **„tryb ciągły”**. Słowo „autopilot” ustawia `state.mode = "continuous"` i od razu startuje pierwszą iterację.
3. Director sam wybiera kolejne zadania z backlogu (P0 → P3), deleguje do subagentów, weryfikuje bramkę, robi review, commituje i przechodzi do następnej iteracji. Nie pytaj go o zgodę na kolejną iterację — sam kontynuuje.
4. **Zatrzymanie** (dowolna z metod):
   - przycisk **„Zatrzymaj pętlę”** w dashboardzie **RustShell Loop**,
   - `powershell -NoProfile -ExecutionPolicy Bypass -File tools\agent-loop.ps1 stop -Detail "<powód>"`,
   - wpisanie frazy **„koniec roboty na dzisiaj”** w czacie Loop Director,
   - utworzenie pliku `.agent-loop/STOP`.
   Director sprawdza STOP przed każdą iteracją oraz po każdym subagencie; kończy bieżącą niezacommitowaną iterację cofnięciem zmian, zapisuje stan i zwalnia lock.
5. **Wznowienie:** wpisz **„wznów pętlę”** w czacie Loop Director — Director wywoła `tools\agent-loop.ps1 resume` i od razu wróci do iteracji. Przycisk **„Wznów pętlę”** w dashboardzie oraz `tools\agent-loop.ps1 resume` czyszczą STOP i ustawiają status `running` (przydatne, gdy pętla jest jeszcze w trakcie zatrzymywania lub gdy startuje ją automacja).

## Dashboard subagentów (canvas RustShell Loop)

Dashboard to canvas Copilot w `.github/extensions/rustshell-loop-dashboard/` (zakres workspace). Pokazuje na żywo:

- status pętli, iterację, aktywny task, heartbeat i lock;
- **Loop Director** — bieżącą fazę, opis, etapy iteracji (wybór → test → implementacja → bramka → review → commit);
- **subagentów na żywo** — kto aktualnie pracuje, nad jakim zadaniem, jaka faza, szczegóły i czas;
- historię wywołań subagentów, strumień zdarzeń, backlog, aktywną kartę zadania, journal i baseline;
- przyciski **Zatrzymaj pętlę** / **Wznów pętlę**.

Otwórz canvas **RustShell Loop** w Agents window (lub poproś agenta: „otwórz dashboard pętli”). Panel odświeża się co sekundę i czyta pliki z `.agent-loop/`.

Aby subagenci byli widoczni na żywo, Loop Director (i subagenci `Tester`/`Refactorer`) zapisują postęp wyłącznie przez:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools\agent-loop.ps1 agent-start -Agent Tester -Task T-002 -Phase test-first -Detail "pisanie testu regresyjnego"
powershell -NoProfile -ExecutionPolicy Bypass -File tools\agent-loop.ps1 progress -Agent Tester -Detail "cargo test --lib fsops"
powershell -NoProfile -ExecutionPolicy Bypass -File tools\agent-loop.ps1 agent-end -Agent Tester -Task T-002 -Status done -Summary "6 testów regresyjnych"
```

Pozostałe komendy skryptu: `phase`, `event`, `heartbeat`, `lock-acquire`, `lock-release`, `stop`, `resume`, `status`.

## Tryb ręczny (pojedyncze iteracje)

1. Wybierz agenta **Loop Director** w czacie.
2. Pierwsza tura (iteracja 0): baseline + audyt startowy + backlog, bez zmian w kodzie.
3. Kolejne tury: napisz **„dalej”** / **„następna iteracja”** — Director wykona dokładnie jedną iterację i zakończy turę raportem.
4. Stop i wznowienie działają jak w trybie ciągłym.

## Automacje (opcjonalnie)

Jeśli host udostępnia lokalne automacje, możesz dodać automację z agentem **Loop Director** i promptem:

```text
Uruchom autopilot pętli doskonalenia RustShell zgodnie z .github/agents/loop-director.agent.md.
Wykonuj iterację za iteracją bez przerwy, dopóki nie istnieje .agent-loop/STOP lub state.status nie będzie stopped/blocked/idle.
Najpierw sprawdź STOP i lock; nie kończ tury po jednej iteracji. Aktualizuj activity.json przez tools/agent-loop.ps1.
```

Nie wybieraj nowego worktree na każdy przebieg — stan `.agent-loop/` musi zostać w tym samym folderze. Zatrzymanie: dashboard lub `.agent-loop/STOP` (kolejne przebiegi odczytają sentinel). Jeżeli harmonogram lokalny jest niedostępny w Twoim hoście, użyj czatu z Loop Director i trybu **autopilot** — pętla działa wtedy bez przerw w ramach jednej tury.

## Zasady bezpieczeństwa

- Praca wyłącznie na gałęzi `agent/improvement-loop`; nigdy na `main`.
- Bez `rustshell.exe --replace`, bez zmian rejestru, bez dotykania `explorer.exe`.
- Bramka: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build` — liczą się tylko nowe problemy względem baseline.
- Jedna iteracja = jedna logiczna zmiana (maks. ~5 plików produkcyjnych, ~300 linii netto diffu).
- Maks. 2 rundy naprawcze na zadanie; po 3 blokadach z rzędu pętla zatrzymuje się ze statusem `blocked`.
- Nigdy nie edytuj `activity.json` ręcznie — używaj `tools/agent-loop.ps1`.

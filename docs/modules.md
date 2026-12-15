# RustShell — katalog modułów i aplikacji

> Jedno miejsce, w którym wiadomo **co już jest**, **co można dodać**, **ile to kosztuje** i **czego nie ruszać**.
> Ostatnia aktualizacja: 2026-12-13.
> Źródła prawdy: [README](../README.md) (stan i pomiary), [plan.md](../plan.md) (spec 1:1, audyty, dziennik), [taskbar-reference.md](taskbar-reference.md) (geometria paska).

## Legenda

| Znacznik | Znaczenie |
| --- | --- |
| ✅ | działa i jest w repo, zweryfikowane na żywo |
| 🟡 | częściowo / do dokończenia |
| ⬜ | planowane, jeszcze nie ma kodu |
| 🧪 | ryzykowne — tylko VM, rejestracja CLSID, hooki globalne |
| 🚫 | poza zakresem — świadomie nie robimy |

**Trudność:** S ≤ 1 dzień · M 2–5 dni · L 1–2 tygodnie · XL > 2 tygodnie (jedna osoba, po godzinach).
**RAM** to docelowy working set modułu — szacunek, nie pomiar. Każdy moduł przed mergem musi dostać realny pomiar.

---

## 1. Rdzeń — to już jest w repo
| Moduł | Status | Plik | Co robi | Ograniczenia |
| --- | --- | --- | --- | --- |
| Pasek zadań | ✅ | [taskbar.rs](../src/taskbar.rs) | pasek per monitor, AppBar/overlay, auto-hide, ukrywanie na pełnym ekranie | rezerwacja work area czeka na decyzję (plan 8.3) |
| Przyciski aplikacji | ✅ | [taskbar.rs](../src/taskbar.rs) | grupowanie po exe, klik/cykl/przywracanie, stabilna kolejność, DPI | brak przeciągania pliku na przycisk |
| Ikony | ✅ | [icons.rs](../src/icons.rs) | cache HICON: `WM_GETICON` → klasa → exe | — |
| Nazwy aplikacji | ✅ | [names.rs](../src/names.rs) | `FileDescription` z zasobu wersji | — |
| Menu kontekstowe | ✅ | [menu.rs](../src/menu.rs) | własny popup Direct2D, pomiar DirectWrite | brak hosta rozszerzeń powłoki |
| Jump lista (odczyt) | ✅ | [jumplist.rs](../src/jumplist.rs) | ostatnie dokumenty z folderu Recent, cache TTL, prefetch | tylko odczyt, nie zapis |
| Przypinanie | ✅ | [pins.rs](../src/pins.rs) | Start + pasek, kolejność, `apps.tsv` | nieprzypięte grupy tylko w pamięci |
| Zegar i kalendarz | ✅ | [calendar.rs](../src/calendar.rs) | flyout, siatka miesiąca, nawigacja | — |
| Tray (host) | ✅ | [tray.rs](../src/tray.rs) | `Shell_TrayWnd`, `Shell_NotifyIcon` przez `WM_COPYDATA`, przekazywanie klików | — |
| Panel ukrytych ikon | ✅ | [overflow.rs](../src/overflow.rs) | siatka 4 kolumn, tooltipy, przeciąganie widoczna/ukryta | kolejność = kolejność rejestracji |
| Start / launcher | ✅ | [launcher.rs](../src/launcher.rs) | Home/All apps/Categories, filtr, UWP, klawiatura | brak wyszukiwania plików |
| Task View | ✅ | [taskview.rs](../src/taskview.rs) | siatka okien z żywymi miniaturami DWM | — |
| Wirtualne pulpity | 🟡 | [desktops.rs](../src/desktops.rs) | przełączanie przez udokumentowane skróty | brak listy/nazw/przypisań okien |
| Podglądy okien | ✅ | [previews.rs](../src/previews.rs) | karty hover z `DwmRegisterThumbnail` | — |
| Aero Peek | ✅ | [peek.rs](../src/peek.rs) | podgląd pulpitu przez miniaturę DWM | — |
| Postęp i badge | ✅ | [progress.rs](../src/progress.rs) | własny protokół `RS_NOTIFY_PROGRESS` | nie `ITaskbarList3` (świadomie) |
| Centrum powiadomień | ✅ | [notify.rs](../src/notify.rs) | ballony `NIF_INFO`, historia, focus/DND | toasty WinRT tylko częściowo |
| Quick Settings | 🟡 | [quicksettings.rs](../src/quicksettings.rs) | suwaki głośności/jasności, bateria, kafelki | Wi-Fi/BT otwierają Ustawienia |
| OSD + klawisze mediów | ✅ | [osd.rs](../src/osd.rs) | głośność, jasność, `RegisterHotKey` | — |
| Audio / bateria | ✅ | [audio.rs](../src/audio.rs) | Core Audio, jasność, bateria | brak miksera per aplikacja |
| Wskaźnik języka | ✅ | [input.rs](../src/input.rs) | chip `EN`/`PL`, `WM_INPUTLANGCHANGE` | — |
| Motyw i akcent | ✅ | [theme.rs](../src/theme.rs) | ciemny/jasny, akcent DWM, wysoki kontrast | Mica tylko na oknach flyoutów |
| Ustawienia paska | ✅ | [settings.rs](../src/settings.rs) | rejestr na żywo + `taskbar.json` | — || Guard tapety | ✅ | [wallpaper.rs](../src/wallpaper.rs) | wykrywa martwe odwołanie do tapety | nie ustawia tapety poza naprawą |
| Skróty klawiszowe | 🟡 | [keyboard.rs](../src/keyboard.rs) | `Win+T`, `Win+B`, `Win+1..9` | Explorer blokuje poza trybem replace |
| Animacje | ✅ | [anim.rs](../src/anim.rs) | fade-in, respektuje „reduce motion” | — |
| Tooltip | ✅ | [tooltip.rs](../src/tooltip.rs) | jedna linia, tray i przyciski | — |
| Trace | ✅ | [trace.rs](../src/trace.rs) | `RUSTSHELL_TRACE=1` → `%TEMP%\rustshell.log` | — |
| Bootstrap i flagi | ✅ | [main.rs](../src/main.rs) | host message-only, DPI, COM, flagi demo | — |
| Tryb `--replace` | ✅ | [taskbar.rs](../src/taskbar.rs) + [tools/](../tools) | ukrycie pasków Explorera, restore, watchdog 1 Hz | pełny shell jeszcze nie |
| Autostart | ✅ | [install-autostart.ps1](../tools/install-autostart.ps1) | start `--replace` przy logowaniu | — |
| Menedżer plików | ✅ | [files.rs](../src/files.rs) + [drag.rs](../src/drag.rs) | nawigacja, breadcrumb, Quick access, dyski, sortowanie, filtr, zmiana nazwy, progres, anulowanie, **karty, dual pane, drzewo katalogów, miniatury i panel podglądu, kosz, undo + kolejka operacji, wyszukiwanie rekurencyjne, OneDrive/UNC/WSL, host menu powłoki, drag & drop out (OLE `CF_HDROP` do przeglądarki/Eksploratora)** | brak siatki miniatur i podglądu hex |
| Silnik operacji plikowych | ✅ | [fsops.rs](../src/fsops.rs) + [trash.rs](../src/trash.rs) | kopiowanie (równoległe), przenoszenie, duplikacja, usuwanie, własny kosz z przywracaniem — własny kod, bez powłoki | brak zapisu archiwów |
| Archiwa ZIP | ✅ | [archive.rs](../src/archive.rs) | odczyt ZIP + **ZIP64**, mapowanie w pamięć, własny DEFLATE (szybkie tabele, bloki stored kopiowane hurtowo, adaptacyjna liczba wątków), rozpakowywanie równoległe | brak tworzenia archiwów, metod innych niż store/deflate |
| Benchmark silnika | ✅ | [bench.rs](../src/bench.rs) | `--bench`: nasz silnik kontra `SHFileOperation` i `tar.exe`, mediana z 3 przebiegów | — |
| UIA / dostępność | ⬜ | — | pełny provider dla Narratora | plan 8.4 |

---

## 2. Aplikacje i moduły do zbudowania

### 2.1. Powłoka, wyszukiwanie, schowek

| ID | Moduł | Co daje | API / technologia | Trudność | Prio | RAM | Zależności |
| --- | --- | --- | --- | --- | --- | --- | --- |
| S1 | **Indexer plików** (Everything-like) | wyszukiwanie plików po nazwie w ms; pozwala wyłączyć `WSearch`/`SearchHost` | USN Journal (`FSCTL_ENUM_USN_DATA`), fallback `FindFirstFileExW`, własna baza | L | P1 | 20–40 MB (usługa) | wymaga admina/SYSTEM, tylko NTFS |
| S2 | **Run dialog / command palette** | zamiennik `Win+R`: ścieżki, zmienne środowiskowe, `shell:`, komendy | `ShellExecuteW`, parser, fuzzy match | S | P1 | < 5 MB | — |
| S3 | **Historia schowka** (Win+V) | tekst/obraz/pliki, przypinanie, wyszukiwanie, limit pamięci | `AddClipboardFormatListener`, `CF_*` | M | P0 | 10–30 MB | tryb replace dla `Win+V` |
| S4 | **Przełącznik Alt+Tab** | własny switcher z miniaturami DWM | `WH_KEYBOARD_LL` + okno popup + `DwmRegisterThumbnail` | M | P1 | 5–10 MB | hook globalny = ryzyko (oznaczyć 🧪) |
| S5 | **Menu Win+X** | własne menu zaawansowane | `menu.rs` | S–M | P2 | < 2 MB | — |
| S6 | **Przycisk Search na pasku** | wejście do S1 (jak Win11) | `taskbar.rs` | S | P2 | < 1 MB | S1 |
| S7 | **Host toastów WinRT** | powiadomienia aplikacji WinRT/Toast | rejestracja AUMID + COM activator | L | P3 | 10–20 MB | 🧪 możliwe konflikty z Action Center |
| S8 | **Rozszerzenie protokołu tray** | badge/overlay/thumb bar dla własnych aplikacji | `WM_COPYDATA` | S | P2 | < 1 MB | `progress.rs` |
| S9 | **Zapis jump list** | własne zadania/ostatnie w aplikacji | `ICustomDestinationList` + CLSID | M | P3 | < 5 MB | 🧪 rejestracja COM |
| S10 | **Domyślne aplikacje** | UI do skojarzeń plików | `ms-settings:` / `IApplicationAssociationRegistration` | S | P3 | < 2 MB | — |

### 2.2. Menedżer plików

Docelowo **osobny proces** (`rustshell-files.exe`) dla izolacji crashy, ale współdzielone fabryki Direct2D mogą zostać w jednym z pakietów.

| ID | Moduł | Co daje | API / technologia | Trudność | Prio | RAM | Zależności |
| --- | --- | --- | --- | --- | --- | --- | --- |
| F0 | **Silnik operacji plikowych** ✅ | kopiowanie, przenoszenie, duplikacja, usuwanie, kosz i rozpakowywanie w całości w Rust — bez `SHFileOperation`/`IFileOperation`, z progresem bajt po bajcie i anulowaniem | `std::fs` + `ReadFile/WriteFile` po 1 MiB, `SetFileTime`, własny recursive walk, własny DEFLATE (tabele dobierane do kodu, hurtowe bloki stored, streaming wyjścia, ZIP64) | M | — | ~0 (bufory 1 MiB, okno 32 KiB) | `src/fsops.rs`, `src/archive.rs`, `src/trash.rs`, benchmark `--bench` |
| F1 | **MVP przeglądarki plików** ✅ | nawigacja, lista/szczegóły, ikony, otwieranie, zmiana nazwy, kopiuj/wklej, duplikacja, rozpakowanie ZIP, karty, dual pane, drzewo, podgląd, kosz, undo/kolejka, szukanie rekurencyjne | Direct2D + `FindFirstFileExW` na wątku roboczym | L | P1 | 99 MB WS / 109 MB private (zmierzone przed podglądem) | `src/files.rs` |
| F2 | **Panel podglądu** ✅ | obraz (WIC, wymiary), tekst z zawijaniem, liczba pozycji folderu, metadane; podgląd hex do zrobienia | WIC + Direct2D, `preview.rs` | M | P2 | +5–10 MB | F1 |
| F3 | **Host rozszerzeń powłoki** ✅ | „Show more options” / Shift+klik: natywne `IContextMenu` (7-Zip, Git, antywirus, Open with) | `IContextMenu`, `IContextMenu::InvokeCommand` | M–L | P2 | +5 MB | F1 |
| F4 | **Drag & drop out** ✅ | przeciąganie plików z nas do przeglądarki, Eksploratora i innych aplikacji OLE | własny `IDataObject` (`CF_HDROP` + `Preferred DropEffect`), `IDropSource`, `DoDragDrop`, `OleInitialize` | M | P2 | +2 MB | F1 |
| F5 | **Karty, dual pane, drzewo** ✅ | wiele kart na panel, dwa niezależne panele, leniwe drzewo katalogów | własny model widoku (`View`/`Pane`) + Direct2D | M | P2 | +5 MB | F1 |
| F6 | **Cache miniatur** ✅ | miniatury w wierszach i podglądzie, worker WIC, cache w pamięci | WIC + cache LRU w pamięci (limit 600) | M | P2 | 10–20 MB | F1 |
| F7 | **Batch rename / archiwa / właściwości / uprawnienia** 🟡 | codzienne narzędzia; archiwa: odczyt ZIP/ZIP64 gotowy, zapis do zrobienia | własny kod + `IPropertyStore`, ACL | M (każde) | P2 | +2–5 MB | F1 |
| F8 | **Kolejka operacji + undo** ✅ | operacje w kolejce, `Ctrl+Z` cofa kosz/kopiowanie/przenoszenie/rozpakowanie/zmianę nazwy/nowy folder | własny scheduler (`VecDeque`) + `UndoOp` | M–L | P2 | +5 MB | F0 |
| F9 | **Disk usage / duplikaty** | analiza zajętości i hash | walk katalogów, BLAKE3 | M | P3 | 10–20 MB | — |
| F10 | **OneDrive / placeholdery** 🟡 | skrót OneDrive w Quick access, normalne operacje na plikach; obsługa atrybutów recall/hydracji do dopracowania | atrybuty `FILE_ATTRIBUTE_RECALL_ON_*` | M | P2 | — | F1 |
| F11 | **UNC / WSL / dyski sieciowe** ✅ | `\\server\share`, `\\wsl.localhost`/`\\wsl$` w Quick access, długie ścieżki `\\?\` | Win32 + `\\?\` long paths | M | P3 | — | F1 |
| F12 | **Szukanie w folderze** ✅ | filtr natychmiastowy po nazwie + rekurencyjne wyszukiwanie w tle (Enter w polu szukania) | własny filtr + worker z anulowaniem | S | — | — | F1 |
| F13 | **Integracja z Eksploratorem** ✅ | wpisy „Open in RustShell Files” w menu folderów/tła/dysków + domyślny handler folderów | `HKCU\Software\Classes`, `--register`/`--register-default`/`--unregister` | S | P2 | — | F1 |

**Poza zakresem F1 (świadomie):** PDF viewer, edytor tekstu, przeglądarka, terminal — nie piszemy ich od nowa.

**Decyzje podjęte w F0/F1 (2026-12-13, zaktualizowane po pakiecie funkcji):**

- **Zero `SHFileOperation`.** Kopiowanie, przenoszenie, duplikacja i usuwanie idą przez `fsops.rs`: rekurencyjny walk, bufory 1 MiB, `SetFileTime` na zachowanie znaczników czasu, anulowanie między chunkami. Konflikt nazw rozstrzyga polityka (`KeepBoth` = „ - Copy", `Replace` = nadpisz, `Skip` = pomiń), a nie okno Explorera.
- **Własny DEFLATE + ZIP64.** `archive.rs` czyta central directory (w tym EOCD64/locator i pola 0x0001), rozpakowuje metody 0 (store) i 8 (deflate) własnym dekoderem Huffmana — bez crate'a `zip`, bez `Shell.Application`. Ścieżki `..`, absolutne i z literą dysku są odrzucane. Bloki `stored` kopiują dane hurtowo z mapy pamięci (z uwzględnieniem bajtów prefetchowanych w akumulatorze bitów), tabele Huffmana mają rozmiar dobrany do najdłuższego kodu, a liczba wątków jest ograniczana do 4, gdy archiwum zdominowane jest przez małe pliki (NTFS/antywirus nie skaluje się wtedy z 16 wątkami).
- **Kosz jest nasz** (`trash.rs`): `Delete` przenosi do `%LOCALAPPDATA%\RustShell\Trash` i zapisuje oryginalną ścieżkę w `trash-index.tsv`; przywracanie, „restore all” i opróżnianie działają bez powłoki. `Shift+Delete` i usuwanie z kosza pytają wprost o trwałe usunięcie.
- **Undo i kolejka** (`files.rs`): `VecDeque<Op>` uruchamia kolejne operacje automatycznie po zakończeniu bieżącej; `UndoOp` zbudowany przez silnik pozwala `Ctrl+Z` cofnąć kosz, kopiowanie/duplikację, przenoszenie, rozpakowanie, zmianę nazwy i nowy folder.
- **Karty, dual pane, drzewo, podgląd** (`files.rs`, `preview.rs`): `State` dereferencjonuje do aktywnej zakładki aktywnego panelu (`View`), więc każda karta/panel ma własną historię, zaznaczenie, sortowanie i wyszukiwanie; miniatury i podgląd obrazów idą przez WIC na wątku roboczym.
- **Host rozszerzeń powłoki** (`shellmenu.rs`): „Show more options” pokazuje natywne `IContextMenu` (7-Zip, Git, antywirus), a `InvokeCommand` przekazuje wybrany numer polecenia.
- **Wyszukiwanie rekurencyjne**: filtr literowy działa natychmiast w bieżącym folderze, a `Enter` w polu szukania uruchamia w tle przeszukiwanie drzewa z anulowaniem i limitem 5000 wyników.
- **Integracja** (`integrate.rs`): `--register` dodaje wpisy w `HKCU\Software\Classes` dla folderów, tła pulpitu i dysków; `--register-default` ustawia też domyślny czasownik folderów; `--unregister` wszystko usuwa.
- **Schowek zostaje systemowy** (`CF_HDROP`), bo tylko wtedy przeciąganie między nami a Eksploratorem działa w obie strony.
- **Okno nie kradnie focusu**, gdy w tle jest pełnoekranowa aplikacja, a `--files-on=1` pozwala otworzyć je od razu na drugim monitorze — czyli tam, gdzie nie przeszkadza.

**Wynik benchmarku `--bench` po optymalizacji (165,9 MB / 1509 pozycji, mediana z 3 przebiegów):**

| Operacja | RustShell | Silnik Windows | Wynik |
| --- | --- | --- | --- |
| kopiowanie | 886 ms | 5,72 s | **~6,5× szybciej** |
| przenoszenie (ten sam wolumen) | 1 ms (`rename`) | 402 ms | **~300× szybciej** |
| usuwanie | 275 ms | 941 ms | **~3,4× szybciej** |
| rozpakowywanie | 674 ms | 805 ms (`tar.exe`) | **~1,2× szybciej** (wcześniej 0,63–0,89×) |
| listowanie 1500 pozycji | 2 ms | — | — |
| duplikacja 96 MB | 78 ms | brak odpowiednika | — |

**Eksploracja, RAM i CPU (pomiar 2026-12-13):**

| Katalog | RustShell (pełny model) | namespace powłoki (`Shell.Application`) | `Get-ChildItem` | goły `read_dir` |
| --- | --- | --- | --- | --- |
| 100 wpisów | 0,15 ms | 3,24 ms | 2,43 ms | 0,06 ms |
| 1 000 | 0,74 ms | 6,3 ms | 19,2 ms | 0,36 ms |
| 10 000 | 7,7–10 ms | 25,7 ms | 170 ms | 4 ms |

| Proces (10 000 wpisów otwarte) | WS | Private | Wątki | Uchwyty |
| --- | --- | --- | --- | --- |
| RustShell (menedżer plików) | 101 MB | 109–135 MB | 19 | ~470 |
| `explorer.exe` (cała powłoka) | 269 MB | 233 MB | 80 | 3 738 |
| + SearchHost / StartMenu / ShellHost / TextInputHost | +445 MB | +540 MB | — | — |

CPU bezczynnie: RustShell 0–31 ms / 10 s (0–0,3% rdzenia), `explorer.exe` 16 ms / 10 s. Oba praktycznie zero.

Co dało przyspieszenie:

1. **Kopiowanie** — usunięty `sync_all()` per plik (to był główny koszt przy 1500 małych plikach), `SetFileTime` przez uchwyt, którego już używamy, oraz **równoległe kopiowanie** plików na wątkach (największe pliki startują pierwsze, żeby jeden duży nie został „ogonem").
2. **Rozpakowywanie** — archiwum jest **mapowane w pamięć** (`CreateFileMapping`), więc wpis to wycinek pamięci, a nie kopia; inflate jest **równoległy**; katalogi docelowe są deduplikowane (1500 plików w jednym folderze nie robi już 1500 × `create_dir_all`); okno wyjściowe 32 KiB zamiast bufora na cały wpis. Później doszły: hurtowe kopiowanie bloków `stored` z prefetchowanego akumulatora (zamiast czytania bit po bicie), tabele Huffmana dobierane do najdłuższego kodu, cache tabel stałych i znaczników czasu, brak nadmiarowej alokacji 256 KiB na mały plik oraz adaptacyjny limit 4 wątków dla archiwów z przewagą małych plików. To odwróciło wynik z 0,63–0,89× na ~1,2× szybszy od `tar.exe`.
3. **Usuwanie** — bez zmian; wynik poprawił się przez ogólniejszy pomiar.

Wąskie gardło rozpakowywania to teraz głównie tworzenie 1500 małych plików na NTFS (skanowanie antywirusowe), a nie sam DEFLATE — bloki `stored` i duże pliki idą już z prędkością zapisu (~1 GB/s). Dalszy krok: opcjonalny zapis przez `FILE_FLAG_SEQUENTIAL_SCAN`/overlapped I/O oraz szybszy zapis przy użyciu `CreateFileW` bez warstwy `std::fs`.

### 2.3. Window manager (to, o co pytałeś wcześniej)
| ID | Moduł | Co daje | API / technologia | Trudność | Prio | RAM | Zależności |
| --- | --- | --- | --- | --- | --- | --- | --- |
| W1 | **Silnik kafelkowania** | master-stack / dwindle / kolumny, per monitor | `SetWinEventHook`, `SetWindowPos`, `DeferWindowPos` | M–L | P1 | 10–20 MB | filtr okien z `taskbar.rs` |
| W2 | **Reguły okien** | float/tile/workspace/always-on-top per exe, klasa, tytuł | własny config JSON | S–M | P1 | < 2 MB | W1 |
| W3 | **Menedżer skrótów** | własne chords, konfiguracja, konflikt z Explorerem | `RegisterHotKey` / `WH_KEYBOARD_LL` | M | P1 | < 2 MB | tryb replace |
| W4 | **Workspace'y / tagi** | własne pulpity z nazwami i przypisaniem okien | `IVirtualDesktopManager` + ukrywanie okien | M–L | P2 | +5 MB | `desktops.rs` |
| W5 | **Snap assist / własny snap** | przyciąganie i strefy | `SetWindowPos` + `WM_ENTERSIZEMOVE` | M | P2 | < 2 MB | W1 |
| W6 | **Animacje okien** | open/close/minimize | tylko własny overlay na miniaturze DWM | L | P3 | — | 🧪 bez hooków DWM się nie da „prawdziwie” |
| W7 | **Always-on-top manager** | lista przypiętych okien, focus-steal guard | `SetWindowPos(HWND_TOPMOST)` | S | P2 | < 1 MB | — |

### 2.4. Pulpit

| ID | Moduł | Co daje | API / technologia | Trudność | Prio | RAM | Zależności |
| --- | --- | --- | --- | --- | --- | --- | --- |
| D1 | **Ikony pulpitu** | własne ikony, zaznaczanie, siatka, zmiana nazwy | `WorkerW`/`Progman`, GDI/D2D | L | P2 | 20–40 MB | decyzja: własny pulpit vs. Explorer |
| D2 | **Menu kontekstowe pulpitu** | Nowy folder/plik, personalizacja | `menu.rs` | S | P2 | < 2 MB | D1 |
| D3 | **Animowana tapeta** | własne „Wallpaper Engine” | DirectComposition + Media Foundation | L | P2 | 20–40 MB | koszt GPU, pauza na baterii |
| D4 | **Tapeta per monitor / pokaz slajdów** | niezależne tapety | `IDesktopWallpaper` | S–M | P2 | < 2 MB | — |
| D5 | **Widgety w Rust** | panel zamiast WebView `Widgets.exe` | Direct2D + HTTP | M | P2 | 10–20 MB | — |
| D6 | **Deskletki (Rainmeter-like)** | zegary, monitoring na pulpicie | D2D + config | L | P3 | +5–10 MB | D1 |

### 2.5. Media i powiadomienia

| ID | Moduł | Co daje | API / technologia | Trudność | Prio | RAM | Zależności |
| --- | --- | --- | --- | --- | --- | --- | --- |
| M1 | **Kontrolki mediów (SMTC)** | now playing + play/pause w QS | `GlobalSystemMediaTransportControlsSessionManager` | M | P1 | 5–10 MB | `quicksettings.rs` |
| M2 | **Mikser per aplikacja** | głośność każdej aplikacji | `IAudioSessionManager2`, `ISimpleAudioVolume` | M | P1 | 5–10 MB | `audio.rs` |
| M3 | **Wi-Fi / BT w QS** | prawdziwe przełączniki | WinRT `Radio`, `NetworkInformation` | M | P2 | +2 MB | `quicksettings.rs` |
| M4 | **Night light** | temperatura barwowa | `SetDeviceGammaRamp` | S–M | P2 | < 1 MB | — |
| M5 | **Harmonogram DND** | focus wg godzin/kalendarza | `notify.rs` | S | P2 | < 1 MB | — |
| M6 | **Wybór urządzenia audio** | przełączanie słuchawki/głośniki | `IPolicyConfig` | M | P2 | < 2 MB | `audio.rs` |

### 2.6. Narzędzia systemowe

| ID | Moduł | Co daje | API / technologia | Trudność | Prio | RAM | Zależności |
| --- | --- | --- | --- | --- | --- | --- | --- |
| T1 | **Screenshot + OCR** | region/okno/pełny ekran, adnotacje, kopiowanie tekstu | `Windows.Graphics.Capture`/GDI, `Windows.Media.Ocr` | M | P1 | 10–20 MB (chwilowo) | — |
| T2 | **Nagrywanie ekranu** | region/okno + audio systemowe | WGC + Media Foundation + WASAPI loopback | L | P2 | 50–150 MB (chwilowo) | T1 |
| T3 | **Color picker** | pobieranie koloru z ekranu | `GetPixel`, overlay | S | P2 | < 2 MB | — |
| T4 | **Lupa / zoom** | powiększanie fragmentu | Magnification API | M | P3 | +5 MB | — |
| T5 | **Podgląd procesów** | CPU/RAM/wątki/uchwyty | `NtQuerySystemInformation` / `sysinfo` | S–M | P2 | 5–10 MB | — |
| T6 | **Podgląd usług** | start/stop, typ uruchomienia | SCM API | S | P3 | < 2 MB | nie zastępuje usług |
| T7 | **Menedżer autostartu** | rejestr Run, Startup, Task Scheduler | `RegEnumValue`, COM | S | P1 | < 2 MB | — |
| T8 | **Zainstalowane aplikacje** | lista + odinstalowanie | klucze `Uninstall`, `msiexec` | S | P2 | < 5 MB | — |
| T9 | **Własne Ustawienia RustShella** | motyw, moduły, skróty, budżety | D2D + `taskbar.json` | M | P1 | 5–10 MB | `settings.rs` |
| T10 | **Menedżer motywów** | palety, akcent, przezroczystość | rejestr + `DwmSetWindowAttribute` | S | P2 | < 2 MB | `theme.rs` |
| T11 | **Zasilanie / bateria** | tryb zasilania, pozostały czas | `GetSystemPowerStatus` | S | P2 | < 1 MB | `audio.rs` |
| T12 | **Hash / weryfikacja plików** | SHA-256/BLAKE3 | `sha2`/`blake3` | S | P3 | < 2 MB | — |

### 2.7. Integracje i tryby

| ID | Moduł | Co daje | API / technologia | Trudność | Prio | RAM | Zależności |
| --- | --- | --- | --- | --- | --- | --- | --- |
| I1 | **Pełne zastąpienie powłoki** | `Shell=RustShell.exe`, bez Explorera w tle | rejestr `Winlogon\Shell`, UAC-safe | M | P0 (cel) | — | watchdog, fallback |
| I2 | **Watchdog + crash recovery** | shell wraca po crashu, Explorer też | usługa `windows-service` + named pipe | M | P0 | ~5 MB (usługa) | I1 |
| I3 | **Provider UIA** | Narrator czyta pasek i flyouty | `IAccessible`/UIA COM | M–L | P1 | < 5 MB | — |
| I4 | **Auto-hide per monitor** | niezależne chowanie | `taskbar.rs` | S | P1 | < 1 MB | — |
| I5 | **Decyzja o rezerwacji work area** | brak dziury 48 px | `ABM_SETPOS` / `SPI_SETWORKAREA` | S–M | P1 | — | plan 8.3 |
| I6 | **Przejęcie `ITaskbarList3`** | natywne badge/postęp | rejestracja CLSID | L | — | — | 🧪 tylko VM |
| I7 | **Skróty `Win+*` w trybie replace** | pełna klawiatura paska | `keyboard.rs` | S | P1 | — | I1 |
| I8 | **Tożsamość toastów (AUMID)** | powiadomienia jak z aplikacji | skrót + AUMID + COM | M | P3 | — | S7 |
| I9 | **Przełącznik shell/Explorer** | bezpieczny powrót jednym poleceniem | skrypty + rejestr | S | P0 | — | I1 |
| I10 | **Helper wyłączania Widgets/telemetrii** | realny zysk RAM bez pisania kodu | polityki/rejestr | S | P2 | — | świadome ryzyko |

---

## 3. Co wchłaniamy z zewnątrz

| Zewnętrzne narzędzie | Zastępuje je | Status |
| --- | --- | --- |
| PowerToys: FancyZones | W1 | ⬜ |
| PowerToys: Run | `launcher.rs` | ✅ (bez file search) |
| PowerToys: PowerRename | F7 | ⬜ |
| PowerToys: ColorPicker | T3 | ⬜ |
| PowerToys: Text Extractor | T1 (OCR) | ⬜ |
| PowerToys: AlwaysOnTop | W7 | ⬜ |
| PowerToys: Keyboard Manager | W3 | ⬜ |
| TranslucentTB | `theme.rs` / pasek | 🟡 |
| StartAllBack / ExplorerPatcher | `taskbar.rs`, `menu.rs`, `launcher.rs` | ✅ (częściowo) |
| Rainmeter | D6 | ⬜ |
| Wallpaper Engine | D3 | ⬜ |
| EarTrumpet | M2 | ⬜ |
| Ditto / Win+V | S3 | ⬜ |
| ShareX / Snipping Tool | T1 | ⬜ |
| AutoHotkey (skróty powłoki) | W3 | ⬜ |
| Everything | S1 | ⬜ |
| TrafficMonitor | tray + D5 | ⬜ |
| Game Bar | T1 / T2 | ⬜ |
| Widgets / Copilot (WebView2) | D5 / wyłączenie | ⬜ (największy zysk RAM) |

---

## 4. Czego nie robimy

| Komponent | Dlaczego |
| --- | --- |
| `dwm.exe` | PPL, podpisany, obowiązkowa kompozycja, prywatny kontrakt z jądrem |
| `winlogon`, ekran blokady, UAC | chronione procesy i secure desktop |
| `lsass`, `csrss`, `smss`, `services.exe` | infrastruktura systemu |
| Jądro i sterowniki | poza zakresem bezpieczeństwa i utrzymania |
| Windows Update, Defender/AV | podpisywanie, wymogi Microsoft, odpowiedzialność |
| `audiodg`, stos sieciowy | własne implementacje nic nie zyskują |
| Pełny host Action Center / toastów | możliwy tylko częściowo (S7) |
| Terminal, edytor, przeglądarka, PDF | nie są „optymalizacją Windows”, tylko nowym produktem |

---

## 5. Budżet pamięci (cele)

| Pozycja | Cel |
| --- | --- |
| Pasek + flyouty (stan obecny) | **89 MB WS / 24 wątki** (zmierzone, 2 monitory) |
| + indexer (usługa) | +20–40 MB |
| + schowek | +10–30 MB |
| + WM / kafelki | +10–20 MB |
| + menedżer plików (osobny proces) | +40–60 MB |
| + widgety / media | +15–30 MB |
| **Razem, wszystko załadowane** | **≤ 200 MB WS** |
| **Idle bez ciężkich modułów** | **≤ 60 MB WS** |

Zasada: żaden moduł nie może podnieść idle CPU powyżej 0 ms/s; pomiar przed każdym mergem.

---

## 6. Kolejność realizacji (fale)

| Fala | Zakres | Definition of Done |
| --- | --- | --- |
| **0 — zrobione** | pasek, tray, Start, Task View, flyouty, replace | pomiary w README, `--restore-taskbar` działa |
| **1 — szybkie zyski (2–4 tyg.)** | S3 schowek, S2 run/palette, T1 screenshot+OCR, T9 ustawienia, I4 auto-hide per monitor, I3 UIA, T7 autostart | każdy moduł ma pomiar RAM/CPU i testy logiki czystej |
| **2 — wyszukiwanie i pliki (4–8 tyg.)** | S1 indexer, F1 MVP, F3 menu kontekstowe, F4 drag&drop | `SearchHost`/`WSearch` można wyłączyć; F1 obsługuje kosz i IFileOperation |
| **3 — window manager (3–5 tyg.)** | W1, W2, W3, S4 Alt+Tab | 4 okna na 2 monitorach kafelkują się bez migotania; reguły z JSON |
| **4 — pulpit i media (4–6 tyg.)** | D1/D3/D4, M1/M2, T2 | tapeta i widgety bez WebView; SMTC działa w QS |
| **5 — pełny shell (2–4 tyg.)** | I1, I2, I5, I7, I9 + polish | logowanie bez Explorera, crash → automatyczny powrót |

Zależności: S1 → F12; F1 → F3/F4/F5/F8; W1 → W2/W4/W5; D1 → D2/D6; I1 → I2/I7/I9.

---

## 7. Zasady inżynierskie

1. **Jeden proces UI + usługa.** Usługa (SYSTEM) tylko dla indeksera i watchdoga; UI nigdy nie wymaga admina.
2. **Izolacja ryzyka.** Menedżer plików i nagrywanie mogą być osobnymi procesami; UI restartuje je bez restartu paska.
3. **Feature flagi.** Każdy moduł da się wyłączyć w `taskbar.json`; domyślnie tylko to, co stabilne.
4. **Panic isolation.** `catch_unwind` na granicach modułów + watchdog; `--restore-taskbar` zawsze działa.
5. **Pomiar przed mergem.** RAM, wątki, uchwyty, idle CPU, czas do pierwszej klatki; wynik dopisany do README.
6. **Zero pracy na wątku UI > 16 ms.** Wolne operacje (index, hash, miniatury, I/O) na wątkach roboczych.
7. **COM na STA.** `IFileOperation`, `IShellItem`, rozszerzenia powłoki tylko na wątku UI/STA.
8. **Dokumentacja razem z kodem.** Nowy moduł → wpis tutaj + akapit w [README](../README.md) i, jeśli zmienia pasek, w [plan.md](../plan.md).
9. **Bezpieczne ustawienia.** Zapis atomowy (temp + rename), walidacja JSON, odtworzenie domyślnych przy błędzie.
10. **Dostępność od początku.** Każdy nowy element interaktywny ma nazwę UIA i obsługę klawiatury albo nie wchodzi.

---

## 8. Checklist „dodaję nowy moduł”

- [ ] `src/<modul>.rs` + wpis `mod` w [main.rs](../src/main.rs)
- [ ] tokeny w [tokens.rs](../src/tokens.rs) zamiast liczb w kodzie
- [ ] ustawienia w `taskbar.json` + walidacja
- [ ] zdarzenia `trace::line` (start, błąd, czas)
- [ ] testy czystej logiki (parsowanie, geometria, decyzje)
- [ ] pomiar RAM/CPU/klatki na 100 % i 200 % DPI
- [ ] flaga `--<modul>-demo` do weryfikacji bez klikania
- [ ] wpis w tym pliku (status, plik, ograniczenia)
- [ ] akapit w [README](../README.md) i, jeśli dotyczy paska, w [plan.md](../plan.md)

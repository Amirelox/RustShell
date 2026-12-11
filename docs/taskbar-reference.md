# Windows 11 taskbar reference - measurements

Generated: 2026-12-11 14:21:00

Produced by `tools/measure-taskbar.ps1`. Values are in DIP: the measuring
process is not DPI aware, so Windows virtualises rectangles to 96 dpi.

## Bars

| Class | x | y | Width | Height | DPI | Scale | Height (DIP) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Shell_TrayWnd | 0 | 1032 | 1920 | 48 | 96 | 1 | 48 |
| Shell_SecondaryTrayWnd | 1920 | 1032 | 1920 | 48 | 192 | 2 | 24 |

## Measured tokens

| Token | Value (DIP) | Source |
| --- | --- | --- |
| bar.height | 48 | GetWindowRect |
| start.width | 55 | UIA ToggleButton Start |
| search.width | 44 | UIA ToggleButton Wyszukaj |
| app.button | 44 x 48 | UIA TaskListButtonAutomationPeer, 18 items |
| app.pitch | 44 | delta X between neighbours |
| tray.slot | 24 | UIA SystemTray.* buttons |
| tray.overflow | 32 | UIA PokaĹĽ ukryte ikony |
| clock.width | 65 | UIA SystemTray.OmniButton |
| right.margin | 8 | bar width minus clock right edge |

- Primary DPI scale: **1**.
- With transparency enabled the sampled bar colour follows the wallpaper,
  so treat the first histogram row as wallpaper-dependent, not a token.

## Colours (pixel sampling)

| Colour | R | G | B | Share |
| --- | --- | --- | --- | --- |
| `#212121` | 33 | 33 | 33 | 29.4 % |
| `#202020` | 32 | 32 | 32 | 29.1 % |
| `#222222` | 34 | 34 | 34 | 14 % |
| `#1F1F1F` | 31 | 31 | 31 | 12.4 % |
| `#434343` | 67 | 67 | 67 | 2.3 % |
| `#232323` | 35 | 35 | 35 | 1.8 % |
| `#1E1E1E` | 30 | 30 | 30 | 1.7 % |
| `#424242` | 66 | 66 | 66 | 1.7 % |
| `#0061FE` | 0 | 97 | 254 | 0.5 % |
| `#00264D` | 0 | 38 | 77 | 0.4 % |

## Elements (UI Automation)

| Depth | Type | Name | Class | AutomationId | x | y | Width | Height |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 0 | Pane |  | Shell_TrayWnd |  | 0 | 1032 | 1920 | 48 |
| 1 | &nbsp;&nbsp;Pane |  | Windows.UI.Input.InputSite.WindowClass |  | 0 | 1032 | 1920 | 48 |
| 2 | &nbsp;&nbsp;&nbsp;&nbsp;Pane |  | Taskbar.TaskbarFrameAutomationPeer | TaskbarFrame | 0 | 1032 | 1920 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Start | ToggleButton | StartButton | 0 | 1032 | 55 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Wyszukaj | ToggleButton | SearchButton | 55 | 1032 | 44 | 48 |
| 4 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Image |  | Microsoft.UI.Xaml.Controls.AnimatedVisualPlayer | Icon | 65 | 1044 | 24 | 24 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Microsoft Teams ? przypi?to | Taskbar.TaskListButtonAutomationPeer | Appid: MSTeams_8wekyb3d8bbwe!MSTeams | 99 | 1032 | 44 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Microsoft Store ? przypi?to | Taskbar.TaskListButtonAutomationPeer | Appid: Microsoft.WindowsStore_8wekyb3d8bbwe!App | 143 | 1032 | 44 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Dropbox ? promocja ? przypi?to | Taskbar.TaskListButtonAutomationPeer | Appid: C27EB4BA.DropboxOEM_xbfy0k16fey96!App | 187 | 1032 | 44 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Planet9 Stub ? przypi?to | Taskbar.TaskListButtonAutomationPeer | Appid: tw.com.ulic.planet9launch | 231 | 1032 | 44 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Eksplorator plik?w ? przypi?to | Taskbar.TaskListButtonAutomationPeer | Appid: Microsoft.Windows.Explorer | 275 | 1032 | 44 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Brave ? 1 uruchomione okno ? przypi?to | Taskbar.TaskListButtonAutomationPeer | Appid: Brave | 319 | 1032 | 44 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Emulator dla deweloper?w Gier Google Play ? przypi?to | Taskbar.TaskListButtonAutomationPeer | Appid: {6D809377-6AF0-444B-8957-A3773F02200E}\Google\Play Games Developer Emulator\Bootstrapper.exe | 363 | 1032 | 44 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Kalendarz ? przypi?to | Taskbar.TaskListButtonAutomationPeer | Appid: microsoft.windowscommunicationsapps_8wekyb3d8bbwe!microsoft.windowslive.calendar | 407 | 1032 | 44 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Visual Studio Code ? 1 uruchomione okno | Taskbar.TaskListButtonAutomationPeer | Appid: Microsoft.VisualStudioCode | 451 | 1032 | 44 | 48 |
| 2 | &nbsp;&nbsp;&nbsp;&nbsp;Button | Poka? ukryte ikony | SystemTray.NormalButton | SystemTrayIcon | 1719 | 1032 | 32 | 48 |
| 2 | &nbsp;&nbsp;&nbsp;&nbsp;Button | Sie? moto?Dost?p do Internetu | SystemTray.AccentButton | SystemTrayIcon | 1755 | 1032 | 24 | 48 |
| 2 | &nbsp;&nbsp;&nbsp;&nbsp;Button | G?o?no?? 2460G5 (NVIDIA High Definition Audio): 53% | SystemTray.OmniButtonCenter | SystemTrayIcon | 1783 | 1032 | 24 | 48 |
| 2 | &nbsp;&nbsp;&nbsp;&nbsp;Button | Moc Stan baterii: w pe?ni na?adowana 100% | SystemTray.AccentButton | SystemTrayIcon | 1811 | 1032 | 28 | 48 |
| 2 | &nbsp;&nbsp;&nbsp;&nbsp;Button | Zegar 14:21??11.?12.?2026 | SystemTray.OmniButton | SystemTrayIcon | 1847 | 1032 | 65 | 48 |
| 1 | &nbsp;&nbsp;Pane |  | TrayNotifyWnd |  | 1719 | 1032 | 201 | 48 |
| 1 | &nbsp;&nbsp;Pane |  | ReBarWindow32 | 40965 | 55 | 1032 | 352 | 48 |
| 2 | &nbsp;&nbsp;&nbsp;&nbsp;Pane | Uruchomione aplikacje | MSTaskSwWClass |  | 55 | 1032 | 352 | 48 |
| 0 | Pane |  | Shell_SecondaryTrayWnd |  | 1920 | 1032 | 1920 | 48 |
| 1 | &nbsp;&nbsp;Pane |  | Windows.UI.Input.InputSite.WindowClass |  | 1920 | 1032 | 960 | 24 |
| 2 | &nbsp;&nbsp;&nbsp;&nbsp;Pane |  | Taskbar.TaskbarFrameAutomationPeer | TaskbarFrame | 1920 | 1032 | 1920 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Start | ToggleButton | StartButton | 1920 | 1032 | 55 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Wyszukaj | ToggleButton | SearchButton | 1975 | 1032 | 44 | 48 |
| 4 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Image |  | Microsoft.UI.Xaml.Controls.AnimatedVisualPlayer | Icon | 1985 | 1044 | 24 | 24 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Microsoft Teams ? przypi?to | Taskbar.TaskListButtonAutomationPeer | Appid: MSTeams_8wekyb3d8bbwe!MSTeams | 2019 | 1032 | 44 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Microsoft Store ? przypi?to | Taskbar.TaskListButtonAutomationPeer | Appid: Microsoft.WindowsStore_8wekyb3d8bbwe!App | 2063 | 1032 | 44 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Dropbox ? promocja ? przypi?to | Taskbar.TaskListButtonAutomationPeer | Appid: C27EB4BA.DropboxOEM_xbfy0k16fey96!App | 2107 | 1032 | 44 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Planet9 Stub ? przypi?to | Taskbar.TaskListButtonAutomationPeer | Appid: tw.com.ulic.planet9launch | 2151 | 1032 | 44 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Eksplorator plik?w ? przypi?to | Taskbar.TaskListButtonAutomationPeer | Appid: Microsoft.Windows.Explorer | 2195 | 1032 | 44 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Brave ? 1 uruchomione okno ? przypi?to | Taskbar.TaskListButtonAutomationPeer | Appid: Brave | 2239 | 1032 | 44 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Emulator dla deweloper?w Gier Google Play ? przypi?to | Taskbar.TaskListButtonAutomationPeer | Appid: {6D809377-6AF0-444B-8957-A3773F02200E}\Google\Play Games Developer Emulator\Bootstrapper.exe | 2283 | 1032 | 44 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Kalendarz ? przypi?to | Taskbar.TaskListButtonAutomationPeer | Appid: microsoft.windowscommunicationsapps_8wekyb3d8bbwe!microsoft.windowslive.calendar | 2327 | 1032 | 44 | 48 |
| 3 | &nbsp;&nbsp;&nbsp;&nbsp;&nbsp;&nbsp;Button | Visual Studio Code ? 1 uruchomione okno | Taskbar.TaskListButtonAutomationPeer | Appid: Microsoft.VisualStudioCode | 2371 | 1032 | 44 | 48 |
| 2 | &nbsp;&nbsp;&nbsp;&nbsp;Button | Zegar 14:21??11.?12.?2026 | SystemTray.OmniButton | SystemTrayIcon | 3767 | 1032 | 65 | 48 |
| 1 | &nbsp;&nbsp;Pane |  | WorkerW |  | 1975 | 1032 | 352 | 48 |
| 2 | &nbsp;&nbsp;&nbsp;&nbsp;Pane |  | MSTaskListWClass |  | 1975 | 1032 | 352 | 48 |


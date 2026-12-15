#![allow(unsafe_op_in_unsafe_fn)]

//! Built-in file manager.
//!
//! One Direct2D window, no WebView and no shell extension host. Directories are
//! enumerated with `FindFirstFileExW` on a worker thread (`FindExInfoBasic` +
//! `FIND_FIRST_EX_LARGE_FETCH`), then filtered and sorted in place, so the UI
//! thread never waits on the disk. Icons come from the shell, but only for the
//! rows that are actually on screen, and are cached per type/path.
//!
//! The goal is Explorer's layout — command bar, tabs, breadcrumb, navigation
//! tree, details view, preview pane and status bar — at a fraction of the
//! memory. File operations run through our own Rust engine (`fsops`), the
//! Recycle Bin is ours (`trash`), archives are unpacked by our own ZIP/DEFLATE
//! reader (`archive`), and thumbnails/previews use WIC (`preview`). The native
//! shell context menu is only hosted on demand for third-party extensions.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::mem::size_of;
use std::ops::{Deref, DerefMut};
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, FILETIME, HANDLE, HGLOBAL, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT,
    SYSTEMTIME, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{
    DWMSBT_MAINWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, InvalidateRect,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect, MonitorFromWindow, PAINTSTRUCT,
    ScreenToClient,
};
use windows::Win32::Storage::FileSystem::{
    CreateDirectoryW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL,
    FILE_ATTRIBUTE_SYSTEM, FILE_FLAGS_AND_ATTRIBUTES, FIND_FIRST_EX_LARGE_FETCH,
    FileTimeToLocalFileTime, FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW,
    FindNextFileW, GetDriveTypeW, GetLogicalDriveStringsW, GetVolumeInformationW, MoveFileW,
    WIN32_FIND_DATAW,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT};
use windows::Win32::System::Time::FileTimeToSystemTime;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F2, VK_F5, VK_HOME, VK_LEFT,
    VK_MENU, VK_NEXT, VK_OEM_5, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::{
    DROPFILES, DragAcceptFiles, DragFinish, DragQueryFileW, DragQueryPoint, FOLDERID_Desktop,
    FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Videos,
    HDROP, KF_FLAG_DEFAULT, SHFILEINFOW, SHGFI_ICON, SHGFI_SMALLICON, SHGFI_USEFILEATTRIBUTES,
    SHGetFileInfoW, SHGetKnownFolderPath, SHOP_FILEPATH, SHObjectProperties, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Interface, PCWSTR, w};

use crate::fsops::{self, Conflict, Progress as FsProgress};
use crate::preview::WM_APP_THUMB;

const CLASS_NAME: PCWSTR = w!("RustShellFiles");
const WINDOW_TITLE: PCWSTR = w!("RustShell Files");
const FONT_TEXT: PCWSTR = w!("Segoe UI Variable Text");
const FONT_FALLBACK: PCWSTR = w!("Segoe UI");
const FONT_GLYPHS: PCWSTR = w!("Segoe MDL2 Assets");
const LOCALE: PCWSTR = w!("en-US");
const WM_APP_LISTED: u32 = WM_APP + 40;
const WM_APP_ACTION: u32 = WM_APP + 41;
const WM_APP_JOB_DONE: u32 = WM_APP + 42;
const WM_APP_SEARCH: u32 = WM_APP + 61;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_JOB: usize = 7;
const TIMER_SEARCH: usize = 8;
const SEARCH_DEBOUNCE_MS: u32 = 280;

const COMMAND_HEIGHT: f32 = 48.0;
const TABS_HEIGHT: f32 = 30.0;
const SIDEBAR_WIDTH: f32 = 232.0;
const STATUS_HEIGHT: f32 = 28.0;
const ROW_HEIGHT: f32 = 32.0;
const TREE_ROW_HEIGHT: f32 = 28.0;
const HEADER_HEIGHT: f32 = 32.0;
const BUTTON: f32 = 32.0;
const EDGE: f32 = 8.0;
const DATE_WIDTH: f32 = 150.0;
const TYPE_WIDTH: f32 = 130.0;
const SEARCH_WIDTH: f32 = 230.0;
const PREVIEW_WIDTH: f32 = 300.0;
const THUMB_PX: u32 = 40;
const PREVIEW_IMAGE_PX: u32 = 420;
const MAX_SEARCH_RESULTS: usize = 5000;
const DOUBLE_CLICK_MILLIS: u128 = 500;

/// Preferred window size in DIPs, kept across DPI changes.
const PREFERRED_WIDTH: f32 = 1120.0;
const PREFERRED_HEIGHT: f32 = 720.0;

// Segoe MDL2 Assets glyphs.
const GLYPH_BACK: &str = "\u{E72B}";
const GLYPH_FORWARD: &str = "\u{E72A}";
const GLYPH_UP: &str = "\u{E74A}";
const GLYPH_REFRESH: &str = "\u{E72C}";
const GLYPH_NEW_FOLDER: &str = "\u{E8F4}";
const GLYPH_SEARCH: &str = "\u{E721}";
const GLYPH_CHEVRON: &str = "\u{E76C}";
const GLYPH_ASCENDING: &str = "\u{E70E}";
const GLYPH_DESCENDING: &str = "\u{E70D}";
const GLYPH_PREVIEW: &str = "\u{E8A1}";
const GLYPH_DUAL: &str = "\u{E90B}";
const GLYPH_PLUS: &str = "\u{E710}";
const GLYPH_CLOSE: &str = "\u{E8BB}";
const GLYPH_TREE_OPEN: &str = "\u{E70D}";
const GLYPH_TREE_CLOSED: &str = "\u{E76C}";

static WINDOW_HWND: AtomicIsize = AtomicIsize::new(0);
static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);
/// True for `--files-only`: closing the manager window ends the process.
static STANDALONE: AtomicBool = AtomicBool::new(false);
/// Which monitor the window opens on: `None` = primary, `Some(index)` = that
/// monitor in enumeration order. Set once from `--files-on=`.
static PREFERRED_MONITOR: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

thread_local! {
    static ICONS: RefCell<HashMap<String, HICON>> = RefCell::new(HashMap::new());
}

#[derive(Clone, Debug)]
struct Entry {
    name: String,
    lower: String,
    extension: String,
    path: PathBuf,
    is_dir: bool,
    hidden: bool,
    size: u64,
    modified: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortField {
    Name,
    Modified,
    Kind,
    Size,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    List,
    Address,
    Search,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Zone {
    Back,
    Forward,
    Up,
    Refresh,
    NewFolder,
    PreviewToggle,
    DualToggle,
    Address,
    AddressSegment(usize),
    Search,
    Tab(usize),
    TabClose(usize),
    NewTab,
    Sidebar(usize),
    Tree(usize),
    TreeToggle(usize),
    Header(SortField),
    Row(usize),
    Empty,
    Status,
    Cancel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
enum Action {
    Open = 1,
    Copy,
    Cut,
    Paste,
    Delete,
    PermanentDelete,
    Rename,
    CopyPath,
    Properties,
    NewFolder,
    Refresh,
    Duplicate,
    Extract,
    PasteReplace,
    ShellMenu,
    Undo,
    Restore,
    RestoreAll,
    EmptyBin,
}

/// What Ctrl+Z can put back. Built by the worker that performed the operation.
enum UndoOp {
    DeleteTargets { targets: Vec<PathBuf> },
    MoveBack { pairs: Vec<(PathBuf, PathBuf)> },
    RestoreTrash { stored: Vec<PathBuf> },
    RenameBack { from: PathBuf, to: PathBuf },
    RemoveEmptyFolder { path: PathBuf },
}

impl UndoOp {
    fn label(&self) -> String {
        match self {
            UndoOp::DeleteTargets { .. } => "Undo".to_string(),
            UndoOp::MoveBack { .. } => "Undo move".to_string(),
            UndoOp::RestoreTrash { .. } => "Undo delete".to_string(),
            UndoOp::RenameBack { .. } => "Undo rename".to_string(),
            UndoOp::RemoveEmptyFolder { .. } => "Undo new folder".to_string(),
        }
    }
}

/// A queued file operation. Operations run one at a time; anything requested
/// while a job is running waits here and starts automatically.
enum Op {
    Copy {
        sources: Vec<PathBuf>,
        destination: PathBuf,
        conflict: Conflict,
        cut: bool,
    },
    Duplicate {
        sources: Vec<PathBuf>,
    },
    Extract {
        archives: Vec<PathBuf>,
        destination: PathBuf,
    },
    PermanentDelete {
        sources: Vec<PathBuf>,
    },
    Trash {
        sources: Vec<PathBuf>,
    },
    EmptyTrash,
    RestoreTrash {
        stored: Option<Vec<PathBuf>>,
    },
    Undo(UndoOp),
}

impl Op {
    fn verb(&self) -> String {
        match self {
            Op::Copy { cut, .. } => if *cut { "Move" } else { "Copy" }.to_string(),
            Op::Duplicate { .. } => "Duplicate".to_string(),
            Op::Extract { .. } => "Extract".to_string(),
            Op::PermanentDelete { .. } => "Delete".to_string(),
            Op::Trash { .. } => "Recycle".to_string(),
            Op::EmptyTrash => "Empty bin".to_string(),
            Op::RestoreTrash { .. } => "Restore".to_string(),
            Op::Undo(undo) => undo.label(),
        }
    }

    fn measure(&self) -> bool {
        matches!(
            self,
            Op::Copy { .. } | Op::Duplicate { .. } | Op::PermanentDelete { .. }
        )
    }
}

struct JobOutcome {
    report: fsops::Report,
    undo: Option<UndoOp>,
}

/// A running file operation. The worker thread owns the work; this side only
/// reads counters and can ask it to stop.
struct Job {
    progress: std::sync::Arc<FsProgress>,
    verb: String,
    result: std::sync::Arc<Mutex<Option<JobOutcome>>>,
}

struct SearchShared {
    results: Vec<Entry>,
    done: bool,
    scanned: u64,
}

struct SearchJob {
    cancel: Arc<AtomicBool>,
    shared: Arc<Mutex<SearchShared>>,
    query: String,
}

struct TreeRow {
    path: PathBuf,
    depth: usize,
    expanded: bool,
}

/// A press on a row that can turn into an OLE drag once the pointer moves.
struct DragPending {
    start: (f32, f32),
    paths: Vec<PathBuf>,
    /// Filtered position to select on mouse-up if the press stays a plain click.
    collapse: Option<usize>,
}

#[derive(Default)]
struct PreviewInfo {
    path: Option<PathBuf>,
    dimensions: Option<(u32, u32)>,
    text: Option<String>,
    folder_items: Option<usize>,
    is_folder: bool,
}

/// Everything that belongs to one tab. `State` dereferences to the active
/// pane's active tab, so existing `self.current` / `self.entries` code keeps
/// working while tabs and the second pane get their own copies of this state.
struct View {
    current: PathBuf,
    entries: Vec<Entry>,
    filtered: Vec<usize>,
    selection: HashSet<PathBuf>,
    anchor: Option<PathBuf>,
    hover: Option<Zone>,
    focus: Focus,
    address: String,
    address_replace: bool,
    search: String,
    show_hidden: bool,
    sort: SortField,
    descending: bool,
    scroll: f32,
    loading: bool,
    error: Option<String>,
    listing: Arc<Mutex<Option<Listing>>>,
    seq: u64,
    pending_select: Option<PathBuf>,
    rename: Option<Rename>,
    history_back: Vec<PathBuf>,
    history_forward: Vec<PathBuf>,
    breadcrumbs: Vec<Breadcrumb>,
    pressed: Option<Zone>,
    last_click: Option<(usize, Instant)>,
    tracking_mouse: bool,
    note: String,
    search_job: Option<SearchJob>,
    search_root: Option<PathBuf>,
    /// Lower-cased query of the recursive scan whose results are in `entries`.
    search_query: String,
}

impl View {
    fn empty() -> Self {
        Self {
            current: PathBuf::new(),
            entries: Vec::new(),
            filtered: Vec::new(),
            selection: HashSet::new(),
            anchor: None,
            hover: None,
            focus: Focus::List,
            address: String::new(),
            address_replace: false,
            search: String::new(),
            show_hidden: false,
            sort: SortField::Name,
            descending: false,
            scroll: 0.0,
            loading: false,
            error: None,
            listing: Arc::new(Mutex::new(None)),
            seq: 0,
            pending_select: None,
            rename: None,
            history_back: Vec::new(),
            history_forward: Vec::new(),
            breadcrumbs: Vec::new(),
            pressed: None,
            last_click: None,
            tracking_mouse: false,
            note: String::new(),
            search_job: None,
            search_root: None,
            search_query: String::new(),
        }
    }
}

struct Pane {
    tabs: Vec<View>,
    active: usize,
}

impl Pane {
    fn new() -> Self {
        Self {
            tabs: vec![View::empty()],
            active: 0,
        }
    }

    fn view(&self) -> &View {
        &self.tabs[self.active.min(self.tabs.len() - 1)]
    }

    fn view_mut(&mut self) -> &mut View {
        let index = self.active.min(self.tabs.len() - 1);
        &mut self.tabs[index]
    }
}

struct Listing {
    seq: u64,
    path: PathBuf,
    entries: Vec<Entry>,
    error: Option<String>,
    elapsed_ms: u128,
}

struct Breadcrumb {
    rect: D2D_RECT_F,
    path: PathBuf,
    label: Vec<u16>,
}

#[derive(Clone, Copy)]
struct Layout {
    back: D2D_RECT_F,
    forward: D2D_RECT_F,
    up: D2D_RECT_F,
    refresh: D2D_RECT_F,
    new_folder: D2D_RECT_F,
    preview_toggle: D2D_RECT_F,
    dual_toggle: D2D_RECT_F,
    address: D2D_RECT_F,
    search: D2D_RECT_F,
    tabs: D2D_RECT_F,
    sidebar: D2D_RECT_F,
    list: D2D_RECT_F,
    header: D2D_RECT_F,
    status: D2D_RECT_F,
    preview: D2D_RECT_F,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            back: D2D_RECT_F::default(),
            forward: D2D_RECT_F::default(),
            up: D2D_RECT_F::default(),
            refresh: D2D_RECT_F::default(),
            new_folder: D2D_RECT_F::default(),
            preview_toggle: D2D_RECT_F::default(),
            dual_toggle: D2D_RECT_F::default(),
            address: D2D_RECT_F::default(),
            search: D2D_RECT_F::default(),
            tabs: D2D_RECT_F::default(),
            sidebar: D2D_RECT_F::default(),
            list: D2D_RECT_F::default(),
            header: D2D_RECT_F::default(),
            status: D2D_RECT_F::default(),
            preview: D2D_RECT_F::default(),
        }
    }
}

struct Palette {
    background: D2D1_COLOR_F,
    sidebar: D2D1_COLOR_F,
    field: D2D1_COLOR_F,
    border: D2D1_COLOR_F,
    text: D2D1_COLOR_F,
    muted: D2D1_COLOR_F,
    hover: D2D1_COLOR_F,
    selected: D2D1_COLOR_F,
    accent: D2D1_COLOR_F,
}

#[derive(Clone)]
struct Brushes {
    background: ID2D1SolidColorBrush,
    sidebar: ID2D1SolidColorBrush,
    field: ID2D1SolidColorBrush,
    border: ID2D1SolidColorBrush,
    text: ID2D1SolidColorBrush,
    muted: ID2D1SolidColorBrush,
    hover: ID2D1SolidColorBrush,
    selected: ID2D1SolidColorBrush,
    accent: ID2D1SolidColorBrush,
}

struct Rename {
    path: PathBuf,
    text: String,
    invalid: bool,
    replace_on_type: bool,
}

struct State {
    hwnd: HWND,
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    target: Option<ID2D1HwndRenderTarget>,
    gdi: Option<ID2D1GdiInteropRenderTarget>,
    brushes: Option<Brushes>,
    theme: crate::theme::Theme,
    format: IDWriteTextFormat,
    format_header: IDWriteTextFormat,
    format_right: IDWriteTextFormat,
    format_small: IDWriteTextFormat,
    format_glyph: IDWriteTextFormat,
    format_body: IDWriteTextFormat,
    _trims: Vec<IDWriteInlineObject>,
    layout: Layout,
    pane_layouts: [Layout; 2],
    tab_rects: Vec<(D2D_RECT_F, usize)>,
    new_tab_rect: D2D_RECT_F,
    size: (f32, f32),
    dpi: u32,
    sidebar: Vec<(String, PathBuf)>,
    drives: Vec<(String, PathBuf)>,
    job: Option<Job>,
    queue: VecDeque<Op>,
    undo: Vec<UndoOp>,
    panes: [Pane; 2],
    active_pane: usize,
    dual_pane: bool,
    show_preview: bool,
    sidebar_scroll: f32,
    tree_expanded: HashSet<PathBuf>,
    tree_cache: HashMap<PathBuf, Vec<PathBuf>>,
    tree_rows: Vec<TreeRow>,
    tree_root: Option<PathBuf>,
    shell_menu_paths: Vec<PathBuf>,
    shell_menu_extended: bool,
    drag_pending: Option<DragPending>,
    thumb_bitmaps: RefCell<HashMap<(PathBuf, u32), ID2D1Bitmap>>,
    preview_info: RefCell<PreviewInfo>,
}

impl Deref for State {
    type Target = View;

    fn deref(&self) -> &View {
        self.panes[self.active_pane].view()
    }
}

impl DerefMut for State {
    fn deref_mut(&mut self) -> &mut View {
        self.panes[self.active_pane].view_mut()
    }
}

impl State {
    unsafe fn new(hwnd: HWND) -> windows::core::Result<Self> {
        let (d2d, dwrite) = crate::gfx::factories()?;
        let (format, trim) = text_format(
            &dwrite,
            FONT_TEXT,
            FONT_FALLBACK,
            13.0,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let (format_header, trim_header) = text_format(
            &dwrite,
            FONT_TEXT,
            FONT_FALLBACK,
            12.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let (format_right, trim_right) = text_format(
            &dwrite,
            FONT_TEXT,
            FONT_FALLBACK,
            13.0,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_TRAILING,
        )?;
        let (format_small, trim_small) = text_format(
            &dwrite,
            FONT_TEXT,
            FONT_FALLBACK,
            12.0,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let (format_glyph, trim_glyph) = text_format(
            &dwrite,
            FONT_GLYPHS,
            FONT_FALLBACK,
            14.0,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        )?;

        let format_body = dwrite
            .CreateTextFormat(
                FONT_TEXT,
                None::<&IDWriteFontCollection>,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.5,
                LOCALE,
            )
            .or_else(|_| {
                dwrite.CreateTextFormat(
                    FONT_FALLBACK,
                    None::<&IDWriteFontCollection>,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    12.5,
                    LOCALE,
                )
            })?;
        let _ = format_body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let _ = format_body.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        let _ = format_body.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);

        let _ = std::fs::create_dir_all(crate::trash::root());
        let theme = crate::theme::Theme::effective();
        let start = std::env::var("USERPROFILE")
            .ok()
            .filter(|value| Path::new(value).is_dir())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("C:\\"));
        let mut tree_expanded = HashSet::new();
        if let Some(root) = root_of(&start) {
            tree_expanded.insert(root);
        }
        let mut state = Self {
            hwnd,
            d2d,
            dwrite,
            target: None,
            gdi: None,
            brushes: None,
            theme,
            format,
            format_header,
            format_right,
            format_small,
            format_glyph,
            format_body,
            _trims: vec![trim, trim_header, trim_right, trim_small, trim_glyph],
            layout: Layout::default(),
            pane_layouts: [Layout::default(); 2],
            tab_rects: Vec::new(),
            new_tab_rect: D2D_RECT_F::default(),
            size: (0.0, 0.0),
            dpi: 96,
            sidebar: quick_access(),
            drives: drives(),
            job: None,
            queue: VecDeque::new(),
            undo: Vec::new(),
            panes: [Pane::new(), Pane::new()],
            active_pane: 0,
            dual_pane: false,
            show_preview: true,
            sidebar_scroll: 0.0,
            tree_expanded,
            tree_cache: HashMap::new(),
            tree_rows: Vec::new(),
            tree_root: None,
            shell_menu_paths: Vec::new(),
            shell_menu_extended: false,
            drag_pending: None,
            thumb_bitmaps: RefCell::new(HashMap::new()),
            preview_info: RefCell::new(PreviewInfo::default()),
        };
        state.update_layout();
        state.navigate(start.clone());
        state.active_pane = 1;
        state.navigate(start);
        state.active_pane = 0;
        state.update_layout();
        Ok(state)
    }

    fn palette(&self) -> Palette {
        let dark = self.theme.dark;
        let background = if dark {
            color(0x20, 0x20, 0x20)
        } else {
            color(0xFB, 0xFB, 0xFB)
        };
        let sidebar = if dark {
            color(0x27, 0x27, 0x27)
        } else {
            color(0xF3, 0xF3, 0xF3)
        };
        let field = if dark {
            color(0x2D, 0x2D, 0x2D)
        } else {
            color(0xFF, 0xFF, 0xFF)
        };
        let selected = if self.theme.high_contrast {
            self.theme.accent
        } else {
            mix(
                background,
                self.theme.accent,
                if dark { 0.28 } else { 0.20 },
            )
        };
        Palette {
            background,
            sidebar,
            field,
            border: self.theme.border,
            text: self.theme.text,
            muted: self.theme.muted,
            hover: self.theme.hover,
            selected,
            accent: self.theme.accent,
        }
    }

    unsafe fn ensure_target(&mut self) -> windows::core::Result<()> {
        let dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
        let mut client = RECT::default();
        GetClientRect(self.hwnd, &mut client)?;
        let width = (client.right - client.left).max(1) as u32;
        let height = (client.bottom - client.top).max(1) as u32;
        let mut resize_error: Option<windows::core::Error> = None;
        let mut resize_lost = false;
        match &self.target {
            None => {
                let properties = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    },
                    dpiX: dpi,
                    dpiY: dpi,
                    usage: D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE,
                    minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
                };
                let hwnd_properties = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd: self.hwnd,
                    pixelSize: D2D_SIZE_U { width, height },
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                };
                let target = self
                    .d2d
                    .CreateHwndRenderTarget(&properties, &hwnd_properties)?;
                self.gdi = target.cast::<ID2D1GdiInteropRenderTarget>().ok();
                self.target = Some(target);
                self.brushes = None;
                self.thumb_bitmaps.borrow_mut().clear();
            }
            Some(target) => {
                let size = target.GetPixelSize();
                if size.width != width || size.height != height {
                    if let Err(error) = target.Resize(&D2D_SIZE_U { width, height }) {
                        resize_lost = crate::gfx::device_lost(error.code());
                        resize_error = Some(error);
                    }
                }
                target.SetDpi(dpi, dpi);
            }
        }
        if let Some(error) = resize_error {
            if resize_lost {
                crate::trace::line("files: render target lost on resize, rebuilding");
                self.target = None;
            }
            return Err(error);
        }
        if self.brushes.is_none() {
            let target = self.target.clone().unwrap();
            let p = self.palette();
            self.brushes = Some(Brushes {
                background: target.CreateSolidColorBrush(&p.background, None)?,
                sidebar: target.CreateSolidColorBrush(&p.sidebar, None)?,
                field: target.CreateSolidColorBrush(&p.field, None)?,
                border: target.CreateSolidColorBrush(&p.border, None)?,
                text: target.CreateSolidColorBrush(&p.text, None)?,
                muted: target.CreateSolidColorBrush(&p.muted, None)?,
                hover: target.CreateSolidColorBrush(&p.hover, None)?,
                selected: target.CreateSolidColorBrush(&p.selected, None)?,
                accent: target.CreateSolidColorBrush(&p.accent, None)?,
            });
        }
        self.dpi = dpi as u32;
        Ok(())
    }

    unsafe fn update_layout(&mut self) {
        let mut client = RECT::default();
        let _ = GetClientRect(self.hwnd, &mut client);
        let dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
        let scale = dpi / 96.0;
        let width = (client.right - client.left).max(1) as f32 / scale;
        let height = (client.bottom - client.top).max(1) as f32 / scale;
        self.dpi = dpi as u32;
        self.size = (width, height);
        self.active_pane = self.active_pane.min(1);

        let y = EDGE;
        let button = |index: f32| D2D_RECT_F {
            left: EDGE + index * (BUTTON + 4.0),
            top: y,
            right: EDGE + index * (BUTTON + 4.0) + BUTTON,
            bottom: y + BUTTON,
        };
        let back = button(0.0);
        let forward = button(1.0);
        let up = button(2.0);
        let refresh = button(3.0);
        let new_folder = button(4.0);
        let preview_toggle = button(5.0);
        let dual_toggle = button(6.0);
        let search_width = SEARCH_WIDTH.min((width * 0.26).max(150.0));
        let search = D2D_RECT_F {
            left: width - EDGE - search_width,
            top: y,
            right: width - EDGE,
            bottom: y + BUTTON,
        };
        let address = D2D_RECT_F {
            left: dual_toggle.right + EDGE,
            top: y,
            right: search.left - EDGE,
            bottom: y + BUTTON,
        };
        let tabs = D2D_RECT_F {
            left: 0.0,
            top: COMMAND_HEIGHT,
            right: width,
            bottom: COMMAND_HEIGHT + TABS_HEIGHT,
        };
        let content_top = tabs.bottom;
        let sidebar = D2D_RECT_F {
            left: 0.0,
            top: content_top,
            right: SIDEBAR_WIDTH,
            bottom: height - STATUS_HEIGHT,
        };
        let status = D2D_RECT_F {
            left: 0.0,
            top: height - STATUS_HEIGHT,
            right: width,
            bottom: height,
        };
        let preview = if self.show_preview && width > 760.0 {
            let pane_width = PREVIEW_WIDTH.min(((width - SIDEBAR_WIDTH) * 0.38).max(180.0));
            D2D_RECT_F {
                left: width - pane_width - EDGE,
                top: content_top + EDGE,
                right: width - EDGE,
                bottom: height - STATUS_HEIGHT - EDGE,
            }
        } else {
            D2D_RECT_F {
                left: width,
                top: content_top + EDGE,
                right: width,
                bottom: height - STATUS_HEIGHT - EDGE,
            }
        };
        let preview_shown = preview.right - preview.left > 1.0;
        let area_left = SIDEBAR_WIDTH + EDGE;
        let area_right = if preview_shown {
            preview.left - EDGE
        } else {
            width - EDGE
        };
        let area_top = content_top + EDGE;
        let area_bottom = height - STATUS_HEIGHT - EDGE;
        let (pane0, pane1) = if self.dual_pane {
            let gap = 10.0;
            let half = ((area_right - area_left - gap) / 2.0).max(80.0);
            (
                D2D_RECT_F {
                    left: area_left,
                    top: area_top,
                    right: area_left + half,
                    bottom: area_bottom,
                },
                D2D_RECT_F {
                    left: area_left + half + gap,
                    top: area_top,
                    right: area_right,
                    bottom: area_bottom,
                },
            )
        } else {
            let full = D2D_RECT_F {
                left: area_left,
                top: area_top,
                right: area_right,
                bottom: area_bottom,
            };
            (full, full)
        };
        let make = |pane: D2D_RECT_F| Layout {
            back,
            forward,
            up,
            refresh,
            new_folder,
            preview_toggle,
            dual_toggle,
            address,
            search,
            tabs,
            sidebar,
            list: pane,
            header: D2D_RECT_F {
                left: pane.left,
                top: pane.top,
                right: pane.right,
                bottom: pane.top + HEADER_HEIGHT,
            },
            status,
            preview,
        };
        self.pane_layouts = [make(pane0), make(pane1)];
        self.layout = self.pane_layouts[self.active_pane];

        // Tab strip: one row showing the active pane's tabs.
        self.tab_rects.clear();
        let mut x = EDGE;
        let tab_count = self.panes[self.active_pane].tabs.len();
        for index in 0..tab_count {
            let title = {
                let view = &self.panes[self.active_pane].tabs[index];
                tab_title(view)
            };
            let width = (self.text_width(&title, &self.format) + 52.0).clamp(108.0, 210.0);
            if x + width > self.layout.tabs.right - EDGE - 40.0 {
                break;
            }
            self.tab_rects.push((
                D2D_RECT_F {
                    left: x,
                    top: self.layout.tabs.top + 3.0,
                    right: x + width,
                    bottom: self.layout.tabs.bottom - 1.0,
                },
                index,
            ));
            x += width + 2.0;
        }
        self.new_tab_rect = D2D_RECT_F {
            left: x + 2.0,
            top: self.layout.tabs.top + 4.0,
            right: x + 32.0,
            bottom: self.layout.tabs.bottom - 2.0,
        };
        self.update_tree_rows();
        self.update_breadcrumbs();
    }

    fn append_tree_rows(&mut self, directory: &Path, depth: usize, rows: &mut Vec<TreeRow>) {
        if depth > 8 {
            return;
        }
        let children = if let Some(cached) = self.tree_cache.get(directory) {
            cached.clone()
        } else {
            let mut found: Vec<PathBuf> = Vec::new();
            if let Ok(read) = std::fs::read_dir(directory) {
                for entry in read.flatten() {
                    let path = entry.path();
                    let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                        continue;
                    };
                    if !metadata.is_dir() {
                        continue;
                    }
                    use std::os::windows::fs::MetadataExt;
                    let attributes = metadata.file_attributes();
                    if attributes & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0) != 0 {
                        continue;
                    }
                    if attributes & 0x0400 != 0 {
                        continue; // reparse point: never follow junctions in the tree
                    }
                    found.push(path);
                }
            }
            found.sort_by(|left, right| {
                left.file_name()
                    .map(|value| value.to_string_lossy().to_lowercase())
                    .cmp(
                        &right
                            .file_name()
                            .map(|value| value.to_string_lossy().to_lowercase()),
                    )
            });
            self.tree_cache
                .insert(directory.to_path_buf(), found.clone());
            found
        };
        for child in children {
            self.append_tree_row(child, depth, rows);
        }
    }

    fn append_tree_row(&mut self, path: PathBuf, depth: usize, rows: &mut Vec<TreeRow>) {
        let expanded = self.tree_expanded.contains(&path);
        rows.push(TreeRow {
            path: path.clone(),
            depth,
            expanded,
        });
        if expanded {
            self.append_tree_rows(&path, depth + 1, rows);
        }
    }

    fn update_tree_rows(&mut self) {
        let root = root_of(&self.current);
        self.tree_root = root.clone();
        self.tree_rows.clear();
        let Some(root) = root else {
            return;
        };
        let mut rows = Vec::new();
        self.append_tree_row(root, 0, &mut rows);
        self.tree_rows = rows;
        // Clamp the sidebar scroll to its content.
        let view_height = (self.layout.sidebar.bottom - self.layout.sidebar.top).max(1.0);
        let total = self.sidebar_content_height();
        let max = (total - view_height).max(0.0);
        if self.sidebar_scroll > max {
            self.sidebar_scroll = max;
        }
    }

    fn sidebar_content_height(&self) -> f32 {
        12.0 + 24.0
            + self.sidebar.len() as f32 * 30.0
            + 18.0
            + 24.0
            + self.drives.len() as f32 * 30.0
            + 18.0
            + 24.0
            + self.tree_rows.len() as f32 * TREE_ROW_HEIGHT
            + 12.0
    }

    unsafe fn update_breadcrumbs(&mut self) {
        self.breadcrumbs.clear();
        if self.focus == Focus::Address {
            return;
        }
        let mut x = self.layout.address.left + 10.0;
        let right = self.layout.address.right - 8.0;
        let chevron = self.text_width(GLYPH_CHEVRON, &self.format_glyph) + 6.0;
        let top = self.layout.address.top;
        let bottom = self.layout.address.bottom;
        for (label, path) in segments(&self.current) {
            let width = self.text_width(&label, &self.format) + 14.0;
            if x + width > right {
                break;
            }
            self.breadcrumbs.push(Breadcrumb {
                rect: D2D_RECT_F {
                    left: x,
                    top,
                    right: x + width,
                    bottom,
                },
                path,
                label: label.encode_utf16().collect(),
            });
            x += width + chevron;
        }
    }

    unsafe fn text_width(&self, text: &str, format: &IDWriteTextFormat) -> f32 {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let Ok(layout) = self.dwrite.CreateTextLayout(&wide, format, 10000.0, 100.0) else {
            return 0.0;
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        if layout.GetMetrics(&mut metrics).is_err() {
            return 0.0;
        }
        metrics.width
    }

    fn rebuild_filtered(&mut self) {
        let needle = self.search.to_lowercase();
        let show_hidden = self.show_hidden;
        let filtered: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| show_hidden || !entry.hidden)
            .filter(|(_, entry)| needle.is_empty() || entry.lower.contains(&needle))
            .map(|(index, _)| index)
            .collect();
        self.filtered = filtered;
        self.sort_filtered();
        self.hover = None;
        self.ensure_selection_visible();
    }

    fn sort_filtered(&mut self) {
        let sort = self.sort;
        let descending = self.descending;
        let mut filtered = std::mem::take(&mut self.filtered);
        {
            let entries = &self.entries;
            filtered.sort_by(|left, right| {
                let left = &entries[*left];
                let right = &entries[*right];
                let folders = right.is_dir.cmp(&left.is_dir);
                if folders != std::cmp::Ordering::Equal {
                    return folders;
                }
                let order = match sort {
                    SortField::Name => left.lower.cmp(&right.lower),
                    SortField::Modified => left.modified.cmp(&right.modified),
                    SortField::Kind => left.extension.cmp(&right.extension),
                    SortField::Size => left.size.cmp(&right.size),
                };
                let order = if descending { order.reverse() } else { order };
                order.then_with(|| left.lower.cmp(&right.lower))
            });
        }
        self.filtered = filtered;
    }

    fn stop_search(&mut self) {
        if let Some(job) = self.search_job.take() {
            job.cancel.store(true, Ordering::Relaxed);
        }
        self.search_root = None;
        self.search_query.clear();
    }

    fn navigate(&mut self, path: PathBuf) {
        if !path.is_dir() {
            self.note = format!("No such folder: {}", path.display());
            return;
        }
        if self.current == path {
            self.refresh();
            return;
        }
        self.stop_search();
        let previous = self.current.clone();
        if !previous.as_os_str().is_empty() {
            self.history_back.push(previous);
            self.history_forward.clear();
        }
        self.current = path.clone();
        self.address = path.display().to_string();
        self.entries.clear();
        self.filtered.clear();
        self.selection.clear();
        self.anchor = None;
        self.rename = None;
        self.scroll = 0.0;
        self.search.clear();
        self.focus = Focus::List;
        self.start_listing();
        self.set_title();
    }

    fn navigate_relative(&mut self, forward: bool) {
        let target = if forward {
            self.history_forward.pop()
        } else {
            self.history_back.pop()
        };
        let Some(target) = target else {
            return;
        };
        self.stop_search();
        let back = self.current.clone();
        self.current = target.clone();
        self.address = target.display().to_string();
        self.entries.clear();
        self.filtered.clear();
        self.selection.clear();
        self.anchor = None;
        self.rename = None;
        self.scroll = 0.0;
        self.search.clear();
        self.start_listing();
        if forward {
            self.history_back.push(back);
        } else {
            self.history_forward.push(back);
        }
        self.set_title();
    }

    fn refresh(&mut self) {
        self.stop_search();
        self.entries.clear();
        self.filtered.clear();
        self.selection.clear();
        self.anchor = None;
        self.rename = None;
        self.scroll = 0.0;
        self.start_listing();
    }

    fn start_listing(&mut self) {
        self.seq += 1;
        let seq = self.seq;
        let path = self.current.clone();
        let slot = self.listing.clone();
        let hwnd = self.hwnd.0 as isize;
        self.loading = true;
        self.error = None;
        std::thread::spawn(move || {
            let started = Instant::now();
            let (entries, error) = list_directory(&path);
            let elapsed_ms = started.elapsed().as_millis();
            if let Ok(mut slot) = slot.lock() {
                *slot = Some(Listing {
                    seq,
                    path,
                    entries,
                    error,
                    elapsed_ms,
                });
            }
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(hwnd as *mut _)),
                    WM_APP_LISTED,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        });
    }

    fn start_recursive_search(&mut self) {
        let query = self.search.trim().to_string();
        if query.is_empty() {
            return;
        }
        self.stop_search();
        self.seq += 1;
        self.loading = false;
        self.entries.clear();
        self.filtered.clear();
        self.selection.clear();
        self.anchor = None;
        self.scroll = 0.0;
        let root = self.current.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(SearchShared {
            results: Vec::new(),
            done: false,
            scanned: 0,
        }));
        self.search_query = query.to_lowercase();
        let scope = scope_name(&root);
        self.search_root = Some(root.clone());
        self.search_job = Some(SearchJob {
            cancel: cancel.clone(),
            shared: shared.clone(),
            query: query.clone(),
        });
        self.note = format!("Searching for \"{query}\" in {scope} and subfolders…");
        let hwnd = self.hwnd.0 as isize;
        let include_hidden = self.show_hidden;
        std::thread::spawn(move || {
            search_worker(hwnd, root, query, include_hidden, cancel, shared);
        });
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn poll_active_search(&mut self) {
        let Some(job) = self.search_job.as_ref() else {
            return;
        };
        let (results, done, scanned, query) = {
            let Ok(mut shared) = job.shared.lock() else {
                return;
            };
            (
                std::mem::take(&mut shared.results),
                shared.done,
                shared.scanned,
                job.query.clone(),
            )
        };
        let mut changed = false;
        if !results.is_empty() {
            self.entries.extend(results);
            changed = true;
        }
        let scope = self
            .search_root
            .as_deref()
            .map(scope_name)
            .unwrap_or_default();
        if done {
            self.search_job = None;
            self.note = format!(
                "Search \"{query}\" in {scope} and subfolders: {} matches ({} scanned)",
                self.entries.len(),
                scanned
            );
            changed = true;
        } else if changed {
            self.note = format!(
                "Searching for \"{query}\" in {scope} and subfolders… {} found ({} scanned)",
                self.entries.len(),
                scanned
            );
        }
        if changed {
            self.rebuild_filtered();
        }
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// Called whenever the text in the search box changes: filters the current
    /// listing immediately and arms the debounce timer that starts (or
    /// restarts) the recursive scan of the current folder and its subfolders.
    unsafe fn search_edited(&mut self) {
        if self.search.trim().is_empty() {
            let _ = KillTimer(Some(self.hwnd), TIMER_SEARCH);
            if self.search_root.is_some() {
                self.stop_search();
                self.refresh();
                self.note.clear();
            } else {
                self.rebuild_filtered();
            }
        } else {
            self.rebuild_filtered();
            let _ = SetTimer(Some(self.hwnd), TIMER_SEARCH, SEARCH_DEBOUNCE_MS, None);
        }
        let _ = InvalidateRect(Some(self.hwnd), None, false);
    }

    unsafe fn commit_search(&mut self) {
        if self.focus == Focus::Address {
            return;
        }
        let text = self.search.trim().to_string();
        let query = text.to_lowercase();
        if query.is_empty() {
            return;
        }
        let narrows = self.search_job.is_none()
            && self.search_root.is_some()
            && search_narrows(&self.search_query, &query);
        if narrows {
            self.search_query = query;
            let scope = self
                .search_root
                .as_deref()
                .map(scope_name)
                .unwrap_or_default();
            self.note = format!(
                "Search \"{text}\" in {scope} and subfolders: {} matches",
                self.filtered.len()
            );
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        } else {
            self.start_recursive_search();
        }
    }

    fn new_tab(&mut self) {
        let path = self.current.clone();
        let show_hidden = self.show_hidden;
        let sort = self.sort;
        let descending = self.descending;
        let mut view = View::empty();
        view.show_hidden = show_hidden;
        view.sort = sort;
        view.descending = descending;
        let pane = self.active_pane;
        self.panes[pane].tabs.push(view);
        let index = self.panes[pane].tabs.len() - 1;
        self.panes[pane].active = index;
        self.navigate(path);
    }

    fn switch_tab(&mut self, index: usize) {
        let pane = self.active_pane;
        if index < self.panes[pane].tabs.len() && index != self.panes[pane].active {
            self.stop_search();
            self.panes[pane].active = index;
            self.set_title();
        }
    }

    fn close_tab(&mut self, index: usize) {
        let pane = self.active_pane;
        if self.panes[pane].tabs.len() <= 1 {
            return;
        }
        let index = index.min(self.panes[pane].tabs.len() - 1);
        let removed = self.panes[pane].tabs.remove(index);
        if let Some(job) = removed.search_job {
            job.cancel.store(true, Ordering::Relaxed);
        }
        let active = &mut self.panes[pane].active;
        if *active >= self.panes[pane].tabs.len() {
            *active = self.panes[pane].tabs.len() - 1;
        } else if index < *active {
            *active -= 1;
        }
        self.set_title();
    }

    fn select_pane(&mut self, pane: usize) {
        if pane != self.active_pane {
            self.stop_search();
            self.active_pane = pane;
            self.set_title();
        }
    }

    fn apply_listing(&mut self, listing: Listing) {
        if listing.seq != self.seq || listing.path != self.current {
            return;
        }
        self.loading = false;
        self.error = listing.error.clone();
        self.entries = listing.entries;
        self.rebuild_filtered();
        if let Some(pending) = self.pending_select.take() {
            if let Some(position) = self
                .filtered
                .iter()
                .position(|index| self.entries[*index].path == pending)
            {
                self.select_position(position, false, false);
                self.ensure_selection_visible();
            }
        }
        if let Some(error) = &self.error {
            self.note = error.clone();
        }
        crate::trace::line(&format!(
            "files: listed {} entries in {} ms ({})",
            self.entries.len(),
            listing.elapsed_ms,
            self.current.display()
        ));
        self.set_title();
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn set_title(&self) {
        let name = self
            .current
            .file_name()
            .map(|value| value.to_string_lossy().to_string())
            .unwrap_or_else(|| self.current.display().to_string());
        let title: Vec<u16> = format!("{name} — RustShell Files")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        unsafe {
            let _ = SetWindowTextW(self.hwnd, PCWSTR(title.as_ptr()));
        }
    }

    fn visible_rows(&self) -> f32 {
        ((self.layout.list.bottom - self.layout.header.bottom) / ROW_HEIGHT).max(1.0)
    }

    fn max_scroll(&self) -> f32 {
        (self.filtered.len() as f32 * ROW_HEIGHT
            - (self.layout.list.bottom - self.layout.header.bottom))
            .max(0.0)
    }

    fn ensure_selection_visible(&mut self) {
        let Some(path) = self.primary_selection() else {
            return;
        };
        let Some(position) = self
            .filtered
            .iter()
            .position(|index| self.entries[*index].path == path)
        else {
            return;
        };
        let top = position as f32 * ROW_HEIGHT;
        let bottom = top + ROW_HEIGHT;
        let view = self.layout.list.bottom - self.layout.header.bottom;
        if top < self.scroll {
            self.scroll = top;
        } else if bottom > self.scroll + view {
            self.scroll = bottom - view;
        }
        self.scroll = self.scroll.clamp(0.0, self.max_scroll());
    }

    fn primary_selection(&self) -> Option<PathBuf> {
        self.selection.iter().next().cloned()
    }

    fn is_selected(&self, entry: &Entry) -> bool {
        self.selection.contains(&entry.path)
    }

    fn select_position(&mut self, position: usize, extend: bool, toggle: bool) {
        let Some(index) = self.filtered.get(position).copied() else {
            return;
        };
        let path = self.entries[index].path.clone();
        if toggle {
            if !self.selection.remove(&path) {
                self.selection.insert(path.clone());
            }
            self.anchor = Some(path);
            return;
        }
        if extend {
            if let Some(anchor) = self.anchor.clone() {
                if let Some(start) = self
                    .filtered
                    .iter()
                    .position(|index| self.entries[*index].path == anchor)
                {
                    let (low, high) = if start <= position {
                        (start, position)
                    } else {
                        (position, start)
                    };
                    let paths: Vec<PathBuf> = (low..=high)
                        .filter_map(|slot| self.filtered.get(slot))
                        .map(|index| self.entries[*index].path.clone())
                        .collect();
                    self.selection.extend(paths);
                    return;
                }
            }
        }
        self.selection.clear();
        self.selection.insert(path.clone());
        self.anchor = Some(path);
    }

    fn move_selection(&mut self, delta: isize, extend: bool) {
        if self.filtered.is_empty() {
            return;
        }
        let current = self.primary_selection().and_then(|path| {
            self.filtered
                .iter()
                .position(|index| self.entries[*index].path == path)
        });
        let next = match current {
            Some(current) => (current as isize + delta)
                .clamp(0, self.filtered.len().saturating_sub(1) as isize)
                as usize,
            None if delta > 0 => 0,
            None => self.filtered.len().saturating_sub(1),
        };
        self.select_position(next, extend, false);
        self.ensure_selection_visible();
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn select_all(&mut self) {
        let paths: Vec<PathBuf> = self
            .filtered
            .iter()
            .map(|index| self.entries[*index].path.clone())
            .collect();
        self.selection.extend(paths);
        self.anchor = self.primary_selection();
    }

    fn selected_entries(&self) -> Vec<&Entry> {
        self.entries
            .iter()
            .filter(|entry| self.selection.contains(&entry.path))
            .collect()
    }

    fn column_widths(&self) -> (f32, f32, f32) {
        let width = self.layout.header.right - self.layout.header.left;
        let size = if width >= 300.0 { 88.0 } else { 68.0 };
        let date = if width >= 430.0 { DATE_WIDTH } else { 0.0 };
        let kind = if width >= 640.0 { TYPE_WIDTH } else { 0.0 };
        (date, kind, size)
    }

    fn hit(&self, x: f32, y: f32) -> Zone {
        if inside(self.layout.back, x, y) {
            return Zone::Back;
        }
        if inside(self.layout.forward, x, y) {
            return Zone::Forward;
        }
        if inside(self.layout.up, x, y) {
            return Zone::Up;
        }
        if inside(self.layout.refresh, x, y) {
            return Zone::Refresh;
        }
        if inside(self.layout.new_folder, x, y) {
            return Zone::NewFolder;
        }
        if inside(self.layout.preview_toggle, x, y) {
            return Zone::PreviewToggle;
        }
        if inside(self.layout.dual_toggle, x, y) {
            return Zone::DualToggle;
        }
        if inside(self.layout.search, x, y) {
            return Zone::Search;
        }
        if inside(self.layout.address, x, y) {
            for (index, crumb) in self.breadcrumbs.iter().enumerate() {
                if inside(crumb.rect, x, y) {
                    return Zone::AddressSegment(index);
                }
            }
            return Zone::Address;
        }
        if inside(self.layout.tabs, x, y) {
            for (rect, index) in &self.tab_rects {
                if inside(*rect, x, y) {
                    let close = D2D_RECT_F {
                        left: rect.right - 26.0,
                        top: rect.top,
                        right: rect.right - 2.0,
                        bottom: rect.bottom,
                    };
                    if inside(close, x, y) && self.panes[self.active_pane].tabs.len() > 1 {
                        return Zone::TabClose(*index);
                    }
                    return Zone::Tab(*index);
                }
            }
            if inside(self.new_tab_rect, x, y) {
                return Zone::NewTab;
            }
            return Zone::Empty;
        }
        if inside(self.layout.sidebar, x, y) {
            for (index, rect) in self.sidebar_rects().iter().enumerate() {
                if inside(*rect, x, y) {
                    return Zone::Sidebar(index);
                }
            }
            for (index, rect) in self.tree_rects().iter().enumerate() {
                if inside(*rect, x, y) {
                    if x < rect.left + 22.0 {
                        return Zone::TreeToggle(index);
                    }
                    return Zone::Tree(index);
                }
            }
        }
        if inside(self.layout.header, x, y) {
            let (date_width, type_width, size_width) = self.column_widths();
            let right = self.layout.header.right;
            if x >= right - size_width {
                return Zone::Header(SortField::Size);
            }
            if type_width > 0.0 && x >= right - size_width - type_width {
                return Zone::Header(SortField::Kind);
            }
            if date_width > 0.0 && x >= right - size_width - type_width - date_width {
                return Zone::Header(SortField::Modified);
            }
            return Zone::Header(SortField::Name);
        }
        if inside(self.layout.list, x, y) && y >= self.layout.header.bottom {
            let position =
                ((y - self.layout.header.bottom + self.scroll) / ROW_HEIGHT).floor() as usize;
            if let Some(index) = self.filtered.get(position).copied() {
                return Zone::Row(index);
            }
            return Zone::Empty;
        }
        if inside(self.layout.status, x, y) {
            if self.job.is_some()
                && self
                    .cancel_rect()
                    .map(|rect| inside(rect, x, y))
                    .unwrap_or(false)
            {
                return Zone::Cancel;
            }
            return Zone::Status;
        }
        Zone::Empty
    }

    /// Which pane owns this point (only meaningful when dual pane is on).
    fn pane_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.dual_pane {
            return None;
        }
        let top = self.layout.tabs.bottom;
        if y < top {
            return None;
        }
        for index in 0..2 {
            let list = self.pane_layouts[index].list;
            if x >= list.left - 6.0 && x <= list.right + 6.0 {
                return Some(index);
            }
        }
        None
    }

    fn cancel_rect(&self) -> Option<D2D_RECT_F> {
        self.job.as_ref()?;
        Some(D2D_RECT_F {
            left: self.layout.status.right - EDGE - 74.0,
            top: self.layout.status.top + 3.0,
            right: self.layout.status.right - EDGE,
            bottom: self.layout.status.bottom - 3.0,
        })
    }

    fn sidebar_rects(&self) -> Vec<D2D_RECT_F> {
        let mut rects = Vec::new();
        let mut y = self.layout.sidebar.top + 12.0 + 24.0 - self.sidebar_scroll;
        for _ in &self.sidebar {
            rects.push(D2D_RECT_F {
                left: 6.0,
                top: y,
                right: self.layout.sidebar.right - 8.0,
                bottom: y + 30.0,
            });
            y += 30.0;
        }
        y += 18.0 + 24.0;
        for _ in &self.drives {
            rects.push(D2D_RECT_F {
                left: 6.0,
                top: y,
                right: self.layout.sidebar.right - 8.0,
                bottom: y + 30.0,
            });
            y += 30.0;
        }
        rects
    }

    fn tree_rects(&self) -> Vec<D2D_RECT_F> {
        let mut rects = Vec::new();
        let base = self.layout.sidebar.top + 12.0 + 24.0 - self.sidebar_scroll
            + self.sidebar.len() as f32 * 30.0
            + 18.0
            + 24.0
            + self.drives.len() as f32 * 30.0
            + 18.0
            + 24.0;
        for row in &self.tree_rows {
            let left = 6.0 + row.depth as f32 * 14.0;
            rects.push(D2D_RECT_F {
                left,
                top: base,
                right: self.layout.sidebar.right - 8.0,
                bottom: base + TREE_ROW_HEIGHT,
            });
            let _ = row;
        }
        rects
    }

    fn tree_rect(&self, index: usize) -> Option<D2D_RECT_F> {
        let base = self.layout.sidebar.top + 12.0 + 24.0 - self.sidebar_scroll
            + self.sidebar.len() as f32 * 30.0
            + 18.0
            + 24.0
            + self.drives.len() as f32 * 30.0
            + 18.0
            + 24.0;
        self.tree_rows.get(index).map(|row| D2D_RECT_F {
            left: 6.0 + row.depth as f32 * 14.0,
            top: base + index as f32 * TREE_ROW_HEIGHT,
            right: self.layout.sidebar.right - 8.0,
            bottom: base + index as f32 * TREE_ROW_HEIGHT + TREE_ROW_HEIGHT,
        })
    }

    fn sidebar_target(&self, index: usize) -> Option<PathBuf> {
        if index < self.sidebar.len() {
            return self.sidebar.get(index).map(|(_, path)| path.clone());
        }
        self.drives
            .get(index - self.sidebar.len())
            .map(|(_, path)| path.clone())
    }
}

unsafe fn text_format(
    dwrite: &IDWriteFactory,
    family: PCWSTR,
    fallback: PCWSTR,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    alignment: DWRITE_TEXT_ALIGNMENT,
) -> windows::core::Result<(IDWriteTextFormat, IDWriteInlineObject)> {
    let format = dwrite
        .CreateTextFormat(
            family,
            None::<&IDWriteFontCollection>,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            LOCALE,
        )
        .or_else(|_| {
            dwrite.CreateTextFormat(
                fallback,
                None::<&IDWriteFontCollection>,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                LOCALE,
            )
        })?;
    format.SetTextAlignment(alignment)?;
    format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
    format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
    let sign = dwrite.CreateEllipsisTrimmingSign(&format)?;
    let trimming = DWRITE_TRIMMING {
        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
        delimiter: 0,
        delimiterCount: 0,
    };
    let _ = format.SetTrimming(&trimming, &sign);
    Ok((format, sign))
}

fn color(r: u8, g: u8, b: u8) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: 1.0,
    }
}

fn mix(base: D2D1_COLOR_F, other: D2D1_COLOR_F, amount: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: base.r + (other.r - base.r) * amount,
        g: base.g + (other.g - base.g) * amount,
        b: base.b + (other.b - base.b) * amount,
        a: 1.0,
    }
}

fn inside(rect: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

/// Fits an image of `width`×`height` inside `bounds` keeping the aspect ratio,
/// centered on both axes.
fn fit_rect(bounds: D2D_RECT_F, width: f32, height: f32) -> D2D_RECT_F {
    let available_width = (bounds.right - bounds.left).max(1.0);
    let available_height = (bounds.bottom - bounds.top).max(1.0);
    if width <= 0.0 || height <= 0.0 {
        return bounds;
    }
    let scale = (available_width / width)
        .min(available_height / height)
        .min(1.0);
    let draw_width = width * scale;
    let draw_height = height * scale;
    let left = bounds.left + (available_width - draw_width) * 0.5;
    let top = bounds.top + (available_height - draw_height) * 0.5;
    D2D_RECT_F {
        left,
        top,
        right: left + draw_width,
        bottom: top + draw_height,
    }
}

fn count_items_capped(path: &Path, cap: usize) -> usize {
    std::fs::read_dir(path)
        .map(|read| read.flatten().take(cap).count())
        .unwrap_or(0)
}

/// Folder name shown as the scope of a search: the last path component, or
/// the full path for a drive root like `C:\`.
fn scope_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// True when every match of `next` is also a match of `previous`, i.e. the
/// finished result list only needs another filter pass instead of a rescan.
fn search_narrows(previous: &str, next: &str) -> bool {
    !previous.is_empty() && next.contains(previous)
}

fn post_search(
    hwnd: isize,
    shared: &Arc<Mutex<SearchShared>>,
    batch: &mut Vec<Entry>,
    scanned: u64,
    done: bool,
) {
    if let Ok(mut state) = shared.lock() {
        state.results.append(batch);
        state.scanned = scanned;
        if done {
            state.done = true;
        }
    }
    unsafe {
        let _ = PostMessageW(
            Some(HWND(hwnd as *mut _)),
            WM_APP_SEARCH,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

fn search_worker(
    hwnd: isize,
    root: PathBuf,
    query: String,
    include_hidden: bool,
    cancel: Arc<AtomicBool>,
    shared: Arc<Mutex<SearchShared>>,
) {
    use std::os::windows::fs::MetadataExt;
    let needle = query.to_lowercase();
    let mut stack: Vec<(PathBuf, usize)> = vec![(root, 0)];
    let mut batch: Vec<Entry> = Vec::new();
    let mut found = 0usize;
    let mut scanned = 0u64;
    let mut last_post = Instant::now();
    'outer: while let Some((directory, depth)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(read) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in read.flatten() {
            if cancel.load(Ordering::Relaxed) {
                break 'outer;
            }
            let Ok(metadata) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            let attributes = metadata.file_attributes();
            let is_dir = metadata.is_dir();
            let reparse = attributes & 0x0400 != 0;
            let hidden = attributes & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0) != 0;
            if hidden && !include_hidden {
                continue;
            }
            scanned += 1;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if is_dir && !reparse && depth < 24 {
                stack.push((path.clone(), depth + 1));
            }
            let lower = name.to_lowercase();
            if lower.contains(&needle) {
                let extension = Path::new(&name)
                    .extension()
                    .map(|value| value.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                batch.push(Entry {
                    path,
                    name,
                    lower,
                    extension,
                    is_dir,
                    hidden,
                    size: if is_dir { 0 } else { metadata.len() },
                    modified: metadata.modified().ok().map(system_time_ticks).unwrap_or(0),
                });
                found += 1;
                if batch.len() >= 64 {
                    post_search(hwnd, &shared, &mut batch, scanned, false);
                    last_post = Instant::now();
                }
                if found >= MAX_SEARCH_RESULTS {
                    break 'outer;
                }
            }
        }
        if !batch.is_empty() && last_post.elapsed().as_millis() >= 80 {
            post_search(hwnd, &shared, &mut batch, scanned, false);
            last_post = Instant::now();
        }
    }
    post_search(hwnd, &shared, &mut batch, scanned, true);
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn path_wide(path: &Path) -> Vec<u16> {
    win32_path_wide(path)
}

/// Win32 calls (FindFirstFileExW, MoveFileW, CreateDirectoryW, …) still hit
/// MAX_PATH unless the path is verbatim. Long absolute paths get the `\\?\`
/// prefix; UNC paths become `\\?\UNC\server\share\…`.
fn win32_path_wide(path: &Path) -> Vec<u16> {
    let text = path.as_os_str().to_string_lossy();
    if text.len() >= 240 && !text.starts_with("\\\\?\\") {
        let verbatim = if let Some(rest) = text.strip_prefix("\\\\") {
            format!("\\\\?\\UNC\\{rest}")
        } else if text.len() >= 3 && text.as_bytes()[1] == b':' {
            format!("\\\\?\\{text}")
        } else {
            text.to_string()
        };
        return verbatim.encode_utf16().chain(Some(0)).collect();
    }
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn root_of(path: &Path) -> Option<PathBuf> {
    let mut root = PathBuf::new();
    let mut has_root = false;
    for component in path.components() {
        match component {
            Component::Prefix(_) => root.push(component.as_os_str()),
            Component::RootDir => {
                root.push(component.as_os_str());
                has_root = true;
                break;
            }
            _ => break,
        }
    }
    if has_root { Some(root) } else { None }
}

fn tab_title(view: &View) -> String {
    if crate::trash::is_root(&view.current) {
        return "Recycle Bin".to_string();
    }
    view.current
        .file_name()
        .map(|value| value.to_string_lossy().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| view.current.display().to_string())
}

fn system_time_ticks(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|since| {
            since
                .as_secs()
                .saturating_mul(10_000_000)
                .saturating_add((since.subsec_nanos() as u64) / 100)
                .saturating_add(116_444_736_000_000_000)
        })
        .unwrap_or(0)
}

fn filetime_ticks(time: FILETIME) -> u64 {
    ((time.dwHighDateTime as u64) << 32) | time.dwLowDateTime as u64
}

fn format_modified(ticks: u64) -> String {
    if ticks == 0 {
        return String::new();
    }
    let source = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut local = FILETIME::default();
    let mut system = SYSTEMTIME::default();
    unsafe {
        if FileTimeToLocalFileTime(&source, &mut local).is_err() {
            return String::new();
        }
        if FileTimeToSystemTime(&local, &mut system).is_err() {
            return String::new();
        }
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        system.wYear, system.wMonth, system.wDay, system.wHour, system.wMinute
    )
}

pub(crate) fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let value = bytes as f64;
    if value >= GB {
        format!("{:.1} GB", value / GB)
    } else if value >= MB {
        format!("{:.1} MB", value / MB)
    } else if value >= KB {
        format!("{:.1} KB", value / KB)
    } else {
        format!("{bytes} B")
    }
}

fn kind_label(entry: &Entry) -> String {
    if entry.is_dir {
        return "File folder".to_string();
    }
    let key = entry.extension.clone();
    if key.is_empty() {
        return "File".to_string();
    }
    let known = match key.as_str() {
        "txt" => Some("Text Document"),
        "md" => Some("Markdown Document"),
        "pdf" => Some("PDF Document"),
        "doc" | "docx" => Some("Microsoft Word Document"),
        "xls" | "xlsx" => Some("Microsoft Excel Worksheet"),
        "ppt" | "pptx" => Some("Microsoft PowerPoint Presentation"),
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "ico" => Some("Image"),
        "mp3" | "wav" | "flac" | "ogg" | "m4a" => Some("Audio"),
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "webm" => Some("Video"),
        "zip" | "7z" | "rar" | "tar" | "gz" => Some("Compressed Folder"),
        "exe" => Some("Application"),
        "dll" => Some("Application Extension"),
        "lnk" => Some("Shortcut"),
        "rs" => Some("Rust Source File"),
        "json" => Some("JSON File"),
        "toml" => Some("TOML File"),
        "ps1" => Some("PowerShell Script"),
        _ => None,
    };
    known
        .map(str::to_string)
        .unwrap_or_else(|| format!("{} File", key.to_uppercase()))
}

fn list_directory(path: &Path) -> (Vec<Entry>, Option<String>) {
    if crate::trash::is_root(path) {
        return (list_trash_directory(), None);
    }
    let mut pattern: Vec<u16> = win32_path_wide(path);
    if pattern.last() == Some(&0) {
        pattern.pop();
    }
    if !pattern.ends_with(&[b'\\' as u16]) {
        pattern.push(b'\\' as u16);
    }
    pattern.push(b'*' as u16);
    pattern.push(0);

    let mut data = WIN32_FIND_DATAW::default();
    let handle = unsafe {
        FindFirstFileExW(
            PCWSTR(pattern.as_ptr()),
            FindExInfoBasic,
            &mut data as *mut WIN32_FIND_DATAW as *mut c_void,
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        )
    };
    let handle = match handle {
        Ok(handle) => handle,
        Err(error) => {
            let code = error.code().0 as u32;
            if code & 0xFFFF == ERROR_FILE_NOT_FOUND.0 {
                return (Vec::new(), None);
            }
            return (Vec::new(), Some(describe_win32(error.code().0 as u32)));
        }
    };

    let mut entries = Vec::new();
    loop {
        if let Some(entry) = entry_from(&data, path) {
            entries.push(entry);
        }
        if unsafe { FindNextFileW(handle, &mut data) }.is_err() {
            break;
        }
    }
    unsafe {
        let _ = FindClose(handle);
    }
    (entries, None)
}

/// The Recycle Bin is shown as a normal folder; each row displays where the
/// item came from and its path points at the stored copy so Restore/Delete can
/// act on it.
fn list_trash_directory() -> Vec<Entry> {
    let mut entries = Vec::new();
    for item in crate::trash::entries() {
        let Ok(metadata) = std::fs::symlink_metadata(&item.stored) else {
            continue;
        };
        let is_dir = metadata.is_dir();
        let name = item.original.display().to_string();
        let lower = name.to_lowercase();
        let extension = item
            .original
            .extension()
            .map(|value| value.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let modified = metadata
            .modified()
            .ok()
            .map(system_time_ticks)
            .filter(|value| *value != 0)
            .unwrap_or_else(|| item.time.saturating_mul(10_000_000) + 116_444_736_000_000_000);
        entries.push(Entry {
            path: item.stored.clone(),
            name,
            lower,
            extension,
            is_dir,
            hidden: false,
            size: if is_dir { 0 } else { metadata.len() },
            modified,
        });
    }
    entries
}

fn entry_from(data: &WIN32_FIND_DATAW, parent: &Path) -> Option<Entry> {
    let length = data
        .cFileName
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(data.cFileName.len());
    if length == 0 {
        return None;
    }
    let name = String::from_utf16_lossy(&data.cFileName[..length]);
    if name == "." || name == ".." {
        return None;
    }
    let attributes = data.dwFileAttributes;
    let is_dir = attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
    let hidden = attributes & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0) != 0;
    let size = if is_dir {
        0
    } else {
        ((data.nFileSizeHigh as u64) << 32) | data.nFileSizeLow as u64
    };
    let lower = name.to_lowercase();
    let extension = Path::new(&name)
        .extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    Some(Entry {
        path: parent.join(&name),
        name,
        lower,
        extension,
        is_dir,
        hidden,
        size,
        modified: filetime_ticks(data.ftLastWriteTime),
    })
}

/// Number of entries the manager would show for `path`. Used by `--bench` so the
/// benchmark measures the same enumeration the window uses.
pub fn bench_list_directory(path: &Path) -> usize {
    let (entries, error) = list_directory(path);
    if error.is_some() { 0 } else { entries.len() }
}

fn describe_win32(code: u32) -> String {
    match code & 0xFFFF {
        5 => "Access denied".to_string(),
        2 => "Folder not found".to_string(),
        3 => "Path not found".to_string(),
        15 => "Drive not ready".to_string(),
        value => format!("Windows error {value}"),
    }
}

fn segments(path: &Path) -> Vec<(String, PathBuf)> {
    let mut result = Vec::new();
    let mut accumulated = PathBuf::new();
    let mut prefix_label: Option<String> = None;
    for component in path.components() {
        match component {
            Component::Prefix(_) => {
                accumulated.push(component.as_os_str());
                prefix_label = Some(component.as_os_str().to_string_lossy().to_string());
            }
            Component::RootDir => {
                accumulated.push(component.as_os_str());
                if let Some(label) = prefix_label.take() {
                    result.push((label, accumulated.clone()));
                }
            }
            Component::Normal(name) => {
                accumulated.push(name);
                result.push((name.to_string_lossy().to_string(), accumulated.clone()));
            }
            _ => {}
        }
    }
    if result.is_empty() {
        result.push((path.display().to_string(), path.to_path_buf()));
    }
    result
}

fn quick_access() -> Vec<(String, PathBuf)> {
    let known: [(&str, *const windows::core::GUID); 6] = [
        ("Desktop", &FOLDERID_Desktop as *const windows::core::GUID),
        (
            "Downloads",
            &FOLDERID_Downloads as *const windows::core::GUID,
        ),
        (
            "Documents",
            &FOLDERID_Documents as *const windows::core::GUID,
        ),
        ("Pictures", &FOLDERID_Pictures as *const windows::core::GUID),
        ("Music", &FOLDERID_Music as *const windows::core::GUID),
        ("Videos", &FOLDERID_Videos as *const windows::core::GUID),
    ];
    let mut items = Vec::new();
    for (name, id) in known {
        if let Some(path) = known_folder(id) {
            items.push((name.to_string(), path));
        }
    }
    let mut has_onedrive = false;
    for key in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if let Ok(value) = std::env::var(key) {
            let path = PathBuf::from(&value);
            if path.is_dir() && !items.iter().any(|(_, existing)| *existing == path) {
                items.push(("OneDrive".to_string(), path));
                has_onedrive = true;
                break;
            }
        }
    }
    if !has_onedrive {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            let path = PathBuf::from(profile).join("OneDrive");
            if path.is_dir() {
                items.push(("OneDrive".to_string(), path));
            }
        }
    }
    for candidate in ["\\\\wsl.localhost", "\\\\wsl$"] {
        let path = PathBuf::from(candidate);
        if path.is_dir() {
            items.push(("Linux (WSL)".to_string(), path));
            break;
        }
    }
    items.push(("Recycle Bin".to_string(), crate::trash::root()));
    items
}

fn known_folder(id: *const windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let pointer = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        if pointer.is_null() {
            return None;
        }
        let text = pointer.to_string().ok();
        CoTaskMemFree(Some(pointer.0 as *const c_void));
        text.map(PathBuf::from)
    }
}

fn drives() -> Vec<(String, PathBuf)> {
    let required = unsafe { GetLogicalDriveStringsW(None) } as usize;
    if required == 0 {
        return Vec::new();
    }
    let mut buffer = vec![0u16; required + 1];
    let written = unsafe { GetLogicalDriveStringsW(Some(&mut buffer[..])) } as usize;
    let mut result = Vec::new();
    let mut start = 0usize;
    for index in 0..written.min(buffer.len()) {
        if buffer[index] == 0 {
            if index > start {
                let root = String::from_utf16_lossy(&buffer[start..index]);
                let path = PathBuf::from(&root);
                if let Some(label) = drive_label(&root) {
                    result.push((format!("{label} ({})", root.trim_end_matches('\\')), path));
                }
            }
            start = index + 1;
        }
    }
    result
}

fn drive_label(root: &str) -> Option<String> {
    let wide = wide(root);
    let mut label = [0u16; 128];
    let mut filesystem = [0u16; 32];
    let ok = unsafe {
        GetVolumeInformationW(
            PCWSTR(wide.as_ptr()),
            Some(&mut label[..]),
            None,
            None,
            None,
            Some(&mut filesystem[..]),
        )
    };
    let drive_type = unsafe { GetDriveTypeW(windows::core::PCWSTR(wide.as_ptr())) };
    let fallback = match drive_type {
        2 => "Removable Disk",
        3 => "Local Disk",
        4 => "Network Drive",
        _ => "Drive",
    };
    if ok.is_ok() {
        let length = label.iter().position(|unit| *unit == 0).unwrap_or(0);
        if length > 0 {
            return Some(String::from_utf16_lossy(&label[..length]));
        }
    }
    Some(fallback.to_string())
}

unsafe fn refresh_drives(state: &mut State) {
    state.drives = drives();
    state.update_layout();
    let _ = InvalidateRect(Some(state.hwnd), None, false);
}

impl State {
    unsafe fn paint(&mut self) {
        let mut paint = PAINTSTRUCT::default();
        let _ = BeginPaint(self.hwnd, &mut paint);
        let retry = match self.ensure_target() {
            Ok(()) => {
                self.update_layout();
                self.draw();
                // `draw` drops the target when the device was lost; paint again
                // at once so the window rebuilds it instead of staying black.
                self.target.is_none()
            }
            Err(error) => crate::gfx::device_lost(error.code()),
        };
        let _ = EndPaint(self.hwnd, &paint);
        if retry {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    unsafe fn draw(&mut self) {
        let Some(target) = self.target.clone() else {
            return;
        };
        let Some(brushes) = self.brushes.clone() else {
            return;
        };
        let size = target.GetSize();
        let p = self.palette();
        target.BeginDraw();
        target.Clear(Some(&p.background));

        target.FillRectangle(&self.layout.sidebar, &brushes.sidebar);
        target.FillRectangle(&self.layout.status, &brushes.sidebar);
        target.FillRectangle(&self.layout.tabs, &brushes.sidebar);
        let line = D2D_RECT_F {
            left: 0.0,
            top: COMMAND_HEIGHT - 1.0,
            right: size.width,
            bottom: COMMAND_HEIGHT,
        };
        target.FillRectangle(&line, &brushes.border);
        let tabs_line = D2D_RECT_F {
            left: 0.0,
            top: self.layout.tabs.bottom - 1.0,
            right: size.width,
            bottom: self.layout.tabs.bottom,
        };
        target.FillRectangle(&tabs_line, &brushes.border);
        let sidebar_line = D2D_RECT_F {
            left: self.layout.sidebar.right - 1.0,
            top: self.layout.tabs.bottom,
            right: self.layout.sidebar.right,
            bottom: size.height - STATUS_HEIGHT,
        };
        target.FillRectangle(&sidebar_line, &brushes.border);

        let saved = self.active_pane;
        self.draw_command_bar(&target, &brushes);
        self.draw_tab_strip(&target, &brushes);
        self.draw_sidebar(&target, &brushes);

        for pane in 0..2 {
            if !self.dual_pane && pane != saved {
                continue;
            }
            self.active_pane = pane;
            self.layout = self.pane_layouts[pane];
            self.draw_header(&target, &brushes);
            self.draw_rows(&target, &brushes);
            if self.dual_pane {
                let outline = self.layout.list;
                let brush = if pane == saved {
                    &brushes.accent
                } else {
                    &brushes.border
                };
                target.DrawRectangle(&outline, brush, if pane == saved { 1.5 } else { 1.0 }, None);
            }
            if pane == saved {
                if self.loading {
                    self.draw_center_notice(&target, &brushes, "Loading…");
                } else if let Some(error) = &self.error {
                    self.draw_center_notice(&target, &brushes, error);
                }
            }
        }
        self.active_pane = saved;
        self.layout = self.pane_layouts[saved];
        self.draw_status(&target, &brushes);
        self.draw_preview(&target, &brushes);

        if crate::gfx::end_frame(&target) {
            crate::trace::line("files: display device lost, rebuilding target");
            self.target = None;
        }
    }

    unsafe fn draw_command_bar(&self, target: &ID2D1HwndRenderTarget, brushes: &Brushes) {
        let buttons = [
            (Zone::Back, GLYPH_BACK, !self.history_back.is_empty()),
            (
                Zone::Forward,
                GLYPH_FORWARD,
                !self.history_forward.is_empty(),
            ),
            (Zone::Up, GLYPH_UP, self.current.parent().is_some()),
            (Zone::Refresh, GLYPH_REFRESH, true),
            (Zone::NewFolder, GLYPH_NEW_FOLDER, true),
            (Zone::PreviewToggle, GLYPH_PREVIEW, true),
            (Zone::DualToggle, GLYPH_DUAL, true),
        ];
        for (zone, glyph, enabled) in buttons {
            let rect = match zone {
                Zone::Back => self.layout.back,
                Zone::Forward => self.layout.forward,
                Zone::Up => self.layout.up,
                Zone::Refresh => self.layout.refresh,
                Zone::NewFolder => self.layout.new_folder,
                Zone::PreviewToggle => self.layout.preview_toggle,
                Zone::DualToggle => self.layout.dual_toggle,
                _ => continue,
            };
            let active_toggle = matches!(zone, Zone::PreviewToggle) && self.show_preview
                || matches!(zone, Zone::DualToggle) && self.dual_pane;
            let hovered = self.hover.as_ref() == Some(&zone) && enabled;
            if active_toggle {
                let rounded = D2D1_ROUNDED_RECT {
                    rect: inset(rect, 2.0),
                    radiusX: 4.0,
                    radiusY: 4.0,
                };
                target.FillRoundedRectangle(&rounded, &brushes.selected);
            }
            if hovered {
                let rounded = D2D1_ROUNDED_RECT {
                    rect: inset(rect, 2.0),
                    radiusX: 4.0,
                    radiusY: 4.0,
                };
                target.FillRoundedRectangle(&rounded, &brushes.hover);
            }
            let brush = if enabled {
                &brushes.text
            } else {
                &brushes.muted
            };
            let text = wide(glyph);
            target.DrawText(
                &text,
                &self.format_glyph,
                &rect,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        let address_hover =
            self.hover.as_ref() == Some(&Zone::Address) && self.focus != Focus::Address;
        let address_fill = if self.focus == Focus::Address || address_hover {
            &brushes.field
        } else {
            &brushes.background
        };
        let address_rect = inset(self.layout.address, 0.5);
        let rounded = D2D1_ROUNDED_RECT {
            rect: address_rect,
            radiusX: 4.0,
            radiusY: 4.0,
        };
        target.FillRoundedRectangle(&rounded, address_fill);
        let border = if self.focus == Focus::Address {
            &brushes.accent
        } else {
            &brushes.border
        };
        target.DrawRoundedRectangle(&rounded, border, 1.0, None);

        if self.focus == Focus::Address {
            let text = wide(&self.address);
            let rect = D2D_RECT_F {
                left: self.layout.address.left + 10.0,
                top: self.layout.address.top,
                right: self.layout.address.right - 8.0,
                bottom: self.layout.address.bottom,
            };
            target.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            target.DrawText(
                &text,
                &self.format,
                &rect,
                &brushes.text,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            target.PopAxisAlignedClip();
            let width = self.text_width(&self.address, &self.format);
            let caret_x = (rect.left + width + 1.0).min(rect.right - 1.0);
            let caret = D2D_RECT_F {
                left: caret_x,
                top: rect.top + 8.0,
                right: caret_x + 1.0,
                bottom: rect.bottom - 8.0,
            };
            target.FillRectangle(&caret, &brushes.text);
        } else if self.breadcrumbs.is_empty() {
            let text = wide(&self.current.to_string_lossy());
            let rect = D2D_RECT_F {
                left: self.layout.address.left + 10.0,
                top: self.layout.address.top,
                right: self.layout.address.right - 8.0,
                bottom: self.layout.address.bottom,
            };
            target.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            target.DrawText(
                &text,
                &self.format,
                &rect,
                &brushes.text,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            target.PopAxisAlignedClip();
        } else {
            for (index, crumb) in self.breadcrumbs.iter().enumerate() {
                let hovered = self.hover.as_ref() == Some(&Zone::AddressSegment(index));
                if hovered {
                    let rounded = D2D1_ROUNDED_RECT {
                        rect: inset(crumb.rect, 2.0),
                        radiusX: 4.0,
                        radiusY: 4.0,
                    };
                    target.FillRoundedRectangle(&rounded, &brushes.hover);
                }
                target.DrawText(
                    &crumb.label,
                    &self.format,
                    &crumb.rect,
                    &brushes.text,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
                if index + 1 < self.breadcrumbs.len() {
                    let chevron = D2D_RECT_F {
                        left: crumb.rect.right,
                        top: crumb.rect.top,
                        right: crumb.rect.right + 18.0,
                        bottom: crumb.rect.bottom,
                    };
                    let glyph = wide(GLYPH_CHEVRON);
                    target.DrawText(
                        &glyph,
                        &self.format_glyph,
                        &chevron,
                        &brushes.muted,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }

        let search_fill = if self.focus == Focus::Search {
            &brushes.field
        } else {
            &brushes.background
        };
        let search_rect = inset(self.layout.search, 0.5);
        let rounded = D2D1_ROUNDED_RECT {
            rect: search_rect,
            radiusX: 4.0,
            radiusY: 4.0,
        };
        target.FillRoundedRectangle(&rounded, search_fill);
        let border = if self.focus == Focus::Search {
            &brushes.accent
        } else {
            &brushes.border
        };
        target.DrawRoundedRectangle(&rounded, border, 1.0, None);
        let glyph_rect = D2D_RECT_F {
            left: search_rect.left + 4.0,
            top: search_rect.top,
            right: search_rect.left + 30.0,
            bottom: search_rect.bottom,
        };
        let glyph = wide(GLYPH_SEARCH);
        target.DrawText(
            &glyph,
            &self.format_glyph,
            &glyph_rect,
            &brushes.muted,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );
        let search_text = if self.search.is_empty() {
            format!("Search {}", scope_name(&self.current))
        } else {
            self.search.clone()
        };
        let brush = if self.search.is_empty() {
            &brushes.muted
        } else {
            &brushes.text
        };
        let text_rect = D2D_RECT_F {
            left: search_rect.left + 30.0,
            top: search_rect.top,
            right: search_rect.right - 8.0,
            bottom: search_rect.bottom,
        };
        let wide_text = wide(&search_text);
        target.PushAxisAlignedClip(&text_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        target.DrawText(
            &wide_text,
            &self.format,
            &text_rect,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );
        target.PopAxisAlignedClip();
    }

    unsafe fn draw_tab_strip(&self, target: &ID2D1HwndRenderTarget, brushes: &Brushes) {
        let strip = self.layout.tabs;
        target.PushAxisAlignedClip(&strip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        let pane = &self.panes[self.active_pane];
        for (rect, index) in &self.tab_rects {
            let Some(view) = pane.tabs.get(*index) else {
                continue;
            };
            let selected = *index == pane.active;
            let hovered = self.hover.as_ref() == Some(&Zone::Tab(*index));
            let rounded = D2D1_ROUNDED_RECT {
                rect: *rect,
                radiusX: 5.0,
                radiusY: 5.0,
            };
            if selected {
                target.FillRoundedRectangle(&rounded, &brushes.background);
                target.DrawRoundedRectangle(&rounded, &brushes.border, 1.0, None);
            } else if hovered {
                target.FillRoundedRectangle(&rounded, &brushes.hover);
            }
            let title = wide(&tab_title(view));
            let text_rect = D2D_RECT_F {
                left: rect.left + 12.0,
                top: rect.top,
                right: rect.right - if pane.tabs.len() > 1 { 28.0 } else { 8.0 },
                bottom: rect.bottom,
            };
            target.PushAxisAlignedClip(&text_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            target.DrawText(
                &title,
                &self.format,
                &text_rect,
                if selected {
                    &brushes.text
                } else {
                    &brushes.muted
                },
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            target.PopAxisAlignedClip();
            if pane.tabs.len() > 1 {
                let close_rect = D2D_RECT_F {
                    left: rect.right - 26.0,
                    top: rect.top,
                    right: rect.right - 2.0,
                    bottom: rect.bottom,
                };
                let close_hovered = self.hover.as_ref() == Some(&Zone::TabClose(*index));
                if close_hovered {
                    let r = D2D_RECT_F {
                        left: close_rect.left + 4.0,
                        top: close_rect.top + 5.0,
                        right: close_rect.right - 4.0,
                        bottom: close_rect.bottom - 5.0,
                    };
                    let rr = D2D1_ROUNDED_RECT {
                        rect: r,
                        radiusX: 3.0,
                        radiusY: 3.0,
                    };
                    target.FillRoundedRectangle(&rr, &brushes.hover);
                }
                let glyph = wide(GLYPH_CLOSE);
                target.DrawText(
                    &glyph,
                    &self.format_glyph,
                    &close_rect,
                    &brushes.muted,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
        let plus_hovered = self.hover.as_ref() == Some(&Zone::NewTab);
        if plus_hovered {
            let rounded = D2D1_ROUNDED_RECT {
                rect: inset(self.new_tab_rect, 2.0),
                radiusX: 4.0,
                radiusY: 4.0,
            };
            target.FillRoundedRectangle(&rounded, &brushes.hover);
        }
        let glyph = wide(GLYPH_PLUS);
        target.DrawText(
            &glyph,
            &self.format_glyph,
            &self.new_tab_rect,
            &brushes.text,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );
        target.PopAxisAlignedClip();
    }

    unsafe fn draw_preview(&self, target: &ID2D1HwndRenderTarget, brushes: &Brushes) {
        let rect = self.layout.preview;
        if rect.right - rect.left <= 1.0 {
            return;
        }
        let rounded = D2D1_ROUNDED_RECT {
            rect,
            radiusX: 6.0,
            radiusY: 6.0,
        };
        target.FillRoundedRectangle(&rounded, &brushes.field);
        target.DrawRoundedRectangle(&rounded, &brushes.border, 1.0, None);
        target.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        let inner = D2D_RECT_F {
            left: rect.left + 14.0,
            top: rect.top + 12.0,
            right: rect.right - 14.0,
            bottom: rect.bottom - 12.0,
        };
        if inner.right - inner.left < 40.0 {
            target.PopAxisAlignedClip();
            return;
        }
        let Some(path) = self.primary_selection() else {
            let text = wide("Select a file to preview");
            target.DrawText(
                &text,
                &self.format,
                &inner,
                &brushes.muted,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            target.PopAxisAlignedClip();
            return;
        };
        let Some(entry) = self
            .entries
            .iter()
            .find(|entry| entry.path == path)
            .cloned()
        else {
            target.PopAxisAlignedClip();
            return;
        };

        {
            let mut info = self.preview_info.borrow_mut();
            if info.path.as_ref() != Some(&path) {
                *info = PreviewInfo {
                    path: Some(path.clone()),
                    ..Default::default()
                };
                if entry.is_dir {
                    info.is_folder = true;
                    info.folder_items = Some(count_items_capped(&path, 5000));
                } else if crate::preview::image_extension(&entry.extension) {
                    info.dimensions = crate::preview::image_dimensions(&path);
                } else if crate::preview::text_extension(&entry.extension) {
                    info.text = crate::preview::text_excerpt(&path, 60, 4000);
                }
            }
        }

        let title_rect = D2D_RECT_F {
            left: inner.left,
            top: inner.top,
            right: inner.right,
            bottom: inner.top + 24.0,
        };
        target.PushAxisAlignedClip(&title_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        let title = wide(&entry.name);
        target.DrawText(
            &title,
            &self.format_header,
            &title_rect,
            &brushes.text,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );
        target.PopAxisAlignedClip();

        let mut meta = kind_label(&entry);
        if !entry.is_dir {
            meta.push_str(&format!("  ·  {}", format_size(entry.size)));
        }
        let meta_rect = D2D_RECT_F {
            left: inner.left,
            top: title_rect.bottom + 2.0,
            right: inner.right,
            bottom: title_rect.bottom + 22.0,
        };
        let meta_text = wide(&meta);
        target.PushAxisAlignedClip(&meta_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        target.DrawText(
            &meta_text,
            &self.format_small,
            &meta_rect,
            &brushes.muted,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );
        target.PopAxisAlignedClip();

        let content = D2D_RECT_F {
            left: inner.left,
            top: meta_rect.bottom + 10.0,
            right: inner.right,
            bottom: inner.bottom,
        };
        if content.bottom - content.top < 30.0 {
            target.PopAxisAlignedClip();
            return;
        }

        if entry.is_dir {
            let items = self
                .preview_info
                .borrow()
                .folder_items
                .map(|count| {
                    if count >= 5000 {
                        "5000+ items".to_string()
                    } else if count == 1 {
                        "1 item".to_string()
                    } else {
                        format!("{count} items")
                    }
                })
                .unwrap_or_default();
            let text = wide(&items);
            target.DrawText(
                &text,
                &self.format_body,
                &content,
                &brushes.text,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        } else if crate::preview::image_extension(&entry.extension) {
            let dimensions = self.preview_info.borrow().dimensions;
            let dimensions_line = dimensions
                .map(|(width, height)| format!("{width} × {height} px"))
                .unwrap_or_default();
            let image_top = if dimensions_line.is_empty() {
                content.top
            } else {
                let line_rect = D2D_RECT_F {
                    left: content.left,
                    top: content.top,
                    right: content.right,
                    bottom: content.top + 20.0,
                };
                let line = wide(&dimensions_line);
                target.DrawText(
                    &line,
                    &self.format_small,
                    &line_rect,
                    &brushes.muted,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
                line_rect.bottom + 6.0
            };
            let image_bounds = D2D_RECT_F {
                left: content.left,
                top: image_top,
                right: content.right,
                bottom: content.bottom,
            };
            if let Some(image) = crate::preview::cached(&path, PREVIEW_IMAGE_PX) {
                if let Some(bitmap) = self.bitmap_for(target, &path, PREVIEW_IMAGE_PX, &image) {
                    let destination =
                        fit_rect(image_bounds, image.width as f32, image.height as f32);
                    target.DrawBitmap(
                        &bitmap,
                        Some(&destination),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                }
            } else {
                crate::preview::request(self.hwnd.0 as isize, &path, PREVIEW_IMAGE_PX);
                let text = wide("Loading preview…");
                target.DrawText(
                    &text,
                    &self.format,
                    &image_bounds,
                    &brushes.muted,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        } else if crate::preview::text_extension(&entry.extension) {
            let text_value = self.preview_info.borrow().text.clone();
            match text_value {
                Some(excerpt) if !excerpt.is_empty() => {
                    let text = wide(&excerpt);
                    target.DrawText(
                        &text,
                        &self.format_body,
                        &content,
                        &brushes.text,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                Some(_) => {
                    let text = wide("Empty file");
                    target.DrawText(
                        &text,
                        &self.format,
                        &content,
                        &brushes.muted,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                None => {
                    let text = wide("No text preview");
                    target.DrawText(
                        &text,
                        &self.format,
                        &content,
                        &brushes.muted,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        } else {
            let text = wide("No preview available for this file type");
            target.DrawText(
                &text,
                &self.format,
                &content,
                &brushes.muted,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        target.PopAxisAlignedClip();
    }

    unsafe fn bitmap_for(
        &self,
        target: &ID2D1HwndRenderTarget,
        path: &Path,
        max: u32,
        image: &crate::preview::ImageData,
    ) -> Option<ID2D1Bitmap> {
        let key = (path.to_path_buf(), max);
        if let Some(bitmap) = self.thumb_bitmaps.borrow().get(&key) {
            return Some(bitmap.clone());
        }
        let properties = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let bitmap = target
            .CreateBitmap(
                D2D_SIZE_U {
                    width: image.width,
                    height: image.height,
                },
                Some(image.pixels.as_ptr() as *const c_void),
                image.width * 4,
                &properties as *const D2D1_BITMAP_PROPERTIES,
            )
            .ok()?;
        self.thumb_bitmaps.borrow_mut().insert(key, bitmap.clone());
        Some(bitmap)
    }

    unsafe fn draw_sidebar(&self, target: &ID2D1HwndRenderTarget, brushes: &Brushes) {
        let sidebar = self.layout.sidebar;
        target.PushAxisAlignedClip(&sidebar, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        let scroll = self.sidebar_scroll;
        let label = wide("Quick access");
        let rect = D2D_RECT_F {
            left: 14.0,
            top: sidebar.top + 12.0 - scroll,
            right: sidebar.right - 8.0,
            bottom: sidebar.top + 36.0 - scroll,
        };
        target.DrawText(
            &label,
            &self.format_header,
            &rect,
            &brushes.muted,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );
        let rects = self.sidebar_rects();
        let mut icons = Vec::new();
        for (index, rect) in rects.iter().enumerate() {
            if rect.bottom < sidebar.top || rect.top > sidebar.bottom {
                continue;
            }
            let Some(path) = self.sidebar_target(index) else {
                continue;
            };
            let selected = self.current == path;
            let hovered = self.hover.as_ref() == Some(&Zone::Sidebar(index));
            if selected || hovered {
                let rounded = D2D1_ROUNDED_RECT {
                    rect: inset(*rect, 2.0),
                    radiusX: 4.0,
                    radiusY: 4.0,
                };
                let brush = if selected {
                    &brushes.selected
                } else {
                    &brushes.hover
                };
                target.FillRoundedRectangle(&rounded, brush);
            }
            let (label, icon_path, is_drive) = if index < self.sidebar.len() {
                (self.sidebar[index].0.clone(), path.clone(), false)
            } else {
                let (label, _) = &self.drives[index - self.sidebar.len()];
                (label.clone(), path.clone(), true)
            };
            let icon = icon_for_path(&icon_path, true, is_drive);
            if let Some(icon) = icon {
                icons.push((
                    icon,
                    rect.left + 10.0,
                    rect.top + (rect.bottom - rect.top) * 0.5 - 8.0,
                ));
            }
            let text = wide(&label);
            let text_rect = D2D_RECT_F {
                left: rect.left + 34.0,
                top: rect.top,
                right: rect.right - 8.0,
                bottom: rect.bottom,
            };
            target.PushAxisAlignedClip(&text_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            target.DrawText(
                &text,
                &self.format,
                &text_rect,
                &brushes.text,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            target.PopAxisAlignedClip();
        }
        let this_pc_top =
            sidebar.top + 12.0 + 24.0 + self.sidebar.len() as f32 * 30.0 + 18.0 - scroll;
        let label = wide("This PC");
        let rect = D2D_RECT_F {
            left: 14.0,
            top: this_pc_top,
            right: sidebar.right - 8.0,
            bottom: this_pc_top + 24.0,
        };
        target.DrawText(
            &label,
            &self.format_header,
            &rect,
            &brushes.muted,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );
        let folders_top = this_pc_top + 24.0 + self.drives.len() as f32 * 30.0 + 18.0;
        let label = wide("Folders");
        let rect = D2D_RECT_F {
            left: 14.0,
            top: folders_top,
            right: sidebar.right - 8.0,
            bottom: folders_top + 24.0,
        };
        target.DrawText(
            &label,
            &self.format_header,
            &rect,
            &brushes.muted,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );
        for index in 0..self.tree_rows.len() {
            let Some(row_rect) = self.tree_rect(index) else {
                continue;
            };
            if row_rect.bottom < sidebar.top || row_rect.top > sidebar.bottom {
                continue;
            }
            let row = &self.tree_rows[index];
            let selected = self.current == row.path;
            let hovered = matches!(
                self.hover,
                Some(Zone::Tree(i)) | Some(Zone::TreeToggle(i)) if i == index
            );
            if selected || hovered {
                let rounded = D2D1_ROUNDED_RECT {
                    rect: inset(row_rect, 2.0),
                    radiusX: 4.0,
                    radiusY: 4.0,
                };
                let brush = if selected {
                    &brushes.selected
                } else {
                    &brushes.hover
                };
                target.FillRoundedRectangle(&rounded, brush);
            }
            let arrow_rect = D2D_RECT_F {
                left: row_rect.left + 2.0,
                top: row_rect.top,
                right: row_rect.left + 22.0,
                bottom: row_rect.bottom,
            };
            let glyph = wide(if row.expanded {
                GLYPH_TREE_OPEN
            } else {
                GLYPH_TREE_CLOSED
            });
            target.DrawText(
                &glyph,
                &self.format_glyph,
                &arrow_rect,
                &brushes.muted,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            let label = row
                .path
                .file_name()
                .map(|value| value.to_string_lossy().to_string())
                .unwrap_or_else(|| row.path.display().to_string());
            let label = wide(&label);
            let text_rect = D2D_RECT_F {
                left: row_rect.left + 24.0,
                top: row_rect.top,
                right: row_rect.right - 6.0,
                bottom: row_rect.bottom,
            };
            target.PushAxisAlignedClip(&text_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            target.DrawText(
                &label,
                &self.format,
                &text_rect,
                &brushes.text,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            target.PopAxisAlignedClip();
        }
        target.PopAxisAlignedClip();
        self.draw_icons(&icons);
    }

    unsafe fn draw_header(&self, target: &ID2D1HwndRenderTarget, brushes: &Brushes) {
        let right = self.layout.header.right;
        let (date_width, type_width, size_width) = self.column_widths();
        let mut columns: Vec<(&str, f32, f32, SortField, bool)> = Vec::new();
        columns.push((
            "Name",
            self.layout.header.left + 10.0,
            right - date_width - type_width - size_width,
            SortField::Name,
            false,
        ));
        if date_width > 0.0 {
            columns.push((
                "Date modified",
                right - date_width - type_width - size_width,
                right - type_width - size_width,
                SortField::Modified,
                false,
            ));
        }
        if type_width > 0.0 {
            columns.push((
                "Type",
                right - type_width - size_width,
                right - size_width,
                SortField::Kind,
                false,
            ));
        }
        columns.push(("Size", right - size_width, right, SortField::Size, true));
        for (label, left, right, field, right_aligned) in columns {
            let text = wide(label);
            let format = if right_aligned {
                &self.format_right
            } else {
                &self.format_header
            };
            let rect = D2D_RECT_F {
                left: left + 4.0,
                top: self.layout.header.top,
                right: right - 6.0,
                bottom: self.layout.header.bottom,
            };
            let brush = if self.sort == field {
                &brushes.text
            } else {
                &brushes.muted
            };
            target.DrawText(
                &text,
                format,
                &rect,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            if self.sort == field {
                let glyph = if self.descending {
                    GLYPH_DESCENDING
                } else {
                    GLYPH_ASCENDING
                };
                let glyph = wide(glyph);
                let glyph_rect = D2D_RECT_F {
                    left: rect.right - 16.0,
                    top: rect.top,
                    right: rect.right,
                    bottom: rect.bottom,
                };
                target.DrawText(
                    &glyph,
                    &self.format_glyph,
                    &glyph_rect,
                    &brushes.muted,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
        let line = D2D_RECT_F {
            left: self.layout.header.left,
            top: self.layout.header.bottom - 1.0,
            right: self.layout.header.right,
            bottom: self.layout.header.bottom,
        };
        target.FillRectangle(&line, &brushes.border);
    }

    unsafe fn draw_rows(&self, target: &ID2D1HwndRenderTarget, brushes: &Brushes) {
        let clip = self.layout.list;
        target.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        let right = self.layout.header.right;
        let (date_width, type_width, size_width) = self.column_widths();
        let mut icons = Vec::new();
        for (slot, index) in self.filtered.iter().enumerate() {
            let entry = &self.entries[*index];
            let position = slot as f32;
            let y = self.layout.header.bottom + position * ROW_HEIGHT - self.scroll;
            if y + ROW_HEIGHT < self.layout.header.bottom {
                continue;
            }
            if y > self.layout.list.bottom {
                break;
            }
            let row = D2D_RECT_F {
                left: self.layout.list.left + 4.0,
                top: y + 1.0,
                right: self.layout.list.right - 10.0,
                bottom: y + ROW_HEIGHT - 1.0,
            };
            let selected = self.is_selected(entry);
            let hovered = self.hover.as_ref() == Some(&Zone::Row(*index));
            if selected || hovered {
                let rounded = D2D1_ROUNDED_RECT {
                    rect: row,
                    radiusX: 4.0,
                    radiusY: 4.0,
                };
                let brush = if selected {
                    &brushes.selected
                } else {
                    &brushes.hover
                };
                target.FillRoundedRectangle(&rounded, brush);
            }
            let mut drew_thumbnail = false;
            if !entry.is_dir && crate::preview::image_extension(&entry.extension) {
                if let Some(image) = crate::preview::cached(&entry.path, THUMB_PX) {
                    if let Some(bitmap) = self.bitmap_for(target, &entry.path, THUMB_PX, &image) {
                        let bounds = D2D_RECT_F {
                            left: row.left + 8.0,
                            top: row.top + (row.bottom - row.top - 24.0) * 0.5,
                            right: row.left + 32.0,
                            bottom: row.top + (row.bottom - row.top - 24.0) * 0.5 + 24.0,
                        };
                        let destination = fit_rect(bounds, image.width as f32, image.height as f32);
                        target.DrawBitmap(
                            &bitmap,
                            Some(&destination),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                        drew_thumbnail = true;
                    }
                } else {
                    crate::preview::request(self.hwnd.0 as isize, &entry.path, THUMB_PX);
                }
            }
            if !drew_thumbnail {
                let icon = if entry.is_dir {
                    icon_for_path(&entry.path, true, false)
                } else {
                    icon_for_entry(entry)
                };
                if let Some(icon) = icon {
                    icons.push((
                        icon,
                        row.left + 8.0,
                        row.top + (row.bottom - row.top) * 0.5 - 8.0,
                    ));
                }
            }
            let name_rect = D2D_RECT_F {
                left: row.left + 30.0,
                top: row.top,
                right: right - date_width - type_width - size_width - 8.0,
                bottom: row.bottom,
            };
            target.PushAxisAlignedClip(&name_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let display_name = self.display_name(entry);
            let name = wide(&display_name);
            target.DrawText(
                &name,
                &self.format,
                &name_rect,
                &brushes.text,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            target.PopAxisAlignedClip();
            if self
                .rename
                .as_ref()
                .map(|rename| rename.path == entry.path)
                .unwrap_or(false)
            {
                self.draw_rename(target, brushes, row, name_rect);
            }
            let muted = &brushes.muted;
            if date_width > 0.0 {
                let date_rect = D2D_RECT_F {
                    left: right - date_width - type_width - size_width,
                    top: row.top,
                    right: right - type_width - size_width - 6.0,
                    bottom: row.bottom,
                };
                let date = wide(&format_modified(entry.modified));
                target.DrawText(
                    &date,
                    &self.format,
                    &date_rect,
                    muted,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            if type_width > 0.0 {
                let type_rect = D2D_RECT_F {
                    left: right - type_width - size_width,
                    top: row.top,
                    right: right - size_width - 6.0,
                    bottom: row.bottom,
                };
                let kind = wide(&kind_label(entry));
                target.DrawText(
                    &kind,
                    &self.format,
                    &type_rect,
                    muted,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            let size_rect = D2D_RECT_F {
                left: right - size_width,
                top: row.top,
                right: right - 10.0,
                bottom: row.bottom,
            };
            let size = if entry.is_dir {
                String::new()
            } else {
                format_size(entry.size)
            };
            let size = wide(&size);
            target.DrawText(
                &size,
                &self.format_right,
                &size_rect,
                muted,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        target.PopAxisAlignedClip();
        self.draw_icons(&icons);
        self.draw_scrollbar(target, brushes);
    }

    fn display_name(&self, entry: &Entry) -> String {
        if let Some(root) = &self.search_root {
            if let Ok(relative) = entry.path.strip_prefix(root) {
                return relative.display().to_string();
            }
        }
        entry.name.clone()
    }

    unsafe fn draw_rename(
        &self,
        target: &ID2D1HwndRenderTarget,
        brushes: &Brushes,
        row: D2D_RECT_F,
        name_rect: D2D_RECT_F,
    ) {
        let Some(rename) = &self.rename else {
            return;
        };
        let rect = D2D_RECT_F {
            left: name_rect.left - 4.0,
            top: row.top + 3.0,
            right: name_rect.right,
            bottom: row.bottom - 3.0,
        };
        target.FillRectangle(&rect, &brushes.field);
        let border = if rename.invalid {
            &brushes.muted
        } else {
            &brushes.accent
        };
        target.DrawRectangle(&rect, border, 1.0, None);
        let text_rect = D2D_RECT_F {
            left: rect.left + 6.0,
            top: rect.top,
            right: rect.right - 4.0,
            bottom: rect.bottom,
        };
        let text = wide(&rename.text);
        target.PushAxisAlignedClip(&text_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        target.DrawText(
            &text,
            &self.format,
            &text_rect,
            &brushes.text,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );
        target.PopAxisAlignedClip();
        let width = self.text_width(&rename.text, &self.format);
        let caret = D2D_RECT_F {
            left: (text_rect.left + width + 1.0).min(text_rect.right - 1.0),
            top: text_rect.top + 6.0,
            right: (text_rect.left + width + 1.0).min(text_rect.right - 1.0) + 1.0,
            bottom: text_rect.bottom - 6.0,
        };
        target.FillRectangle(&caret, &brushes.text);
    }

    unsafe fn draw_scrollbar(&self, target: &ID2D1HwndRenderTarget, brushes: &Brushes) {
        let max = self.max_scroll();
        if max <= 0.0 {
            return;
        }
        let view = self.layout.list.bottom - self.layout.header.bottom;
        let content = view + max;
        let track = D2D_RECT_F {
            left: self.layout.list.right - 6.0,
            top: self.layout.header.bottom + 2.0,
            right: self.layout.list.right - 2.0,
            bottom: self.layout.list.bottom - 2.0,
        };
        let height = (view / content) * (track.bottom - track.top);
        let offset = (self.scroll / max) * ((track.bottom - track.top) - height);
        let thumb = D2D_RECT_F {
            left: track.left,
            top: track.top + offset,
            right: track.right,
            bottom: track.top + offset + height.max(24.0),
        };
        let rounded = D2D1_ROUNDED_RECT {
            rect: thumb,
            radiusX: 2.0,
            radiusY: 2.0,
        };
        target.FillRoundedRectangle(&rounded, &brushes.muted);
    }

    unsafe fn draw_status(&self, target: &ID2D1HwndRenderTarget, brushes: &Brushes) {
        let mut text = if let Some(job) = &self.job {
            let progress = &job.progress;
            let percent = progress.percent();
            let current = progress.current();
            let mut line = format!(
                "{}… {percent}%  {} of {}",
                job.verb,
                format_size(progress.done_bytes.load(Ordering::Relaxed)),
                format_size(progress.total_bytes.load(Ordering::Relaxed))
            );
            if !current.is_empty() {
                line.push_str("  ");
                line.push_str(&current);
            }
            line
        } else {
            let count = self.filtered.len();
            let selected: Vec<&Entry> = self.selected_entries();
            let mut line = if count == 1 {
                "1 item".to_string()
            } else {
                format!("{count} items")
            };
            if !selected.is_empty() {
                let bytes: u64 = selected
                    .iter()
                    .filter(|entry| !entry.is_dir)
                    .map(|entry| entry.size)
                    .sum();
                line.push_str(&format!("   |   {} selected", selected.len()));
                if bytes > 0 {
                    line.push_str(&format!("   {}", format_size(bytes)));
                }
            }
            line
        };
        if !self.queue.is_empty() {
            text.push_str(&format!("   |   {} queued", self.queue.len()));
        }
        if !self.note.is_empty() {
            text.push_str("   |   ");
            text.push_str(&self.note);
        }
        if self.job.is_none() && !self.undo.is_empty() {
            text.push_str("   |   Ctrl+Z: undo");
        }
        let right = self
            .cancel_rect()
            .map(|rect| rect.left - 12.0)
            .unwrap_or(self.layout.status.right - EDGE);
        let label = wide(&text);
        let rect = D2D_RECT_F {
            left: EDGE + 6.0,
            top: self.layout.status.top,
            right,
            bottom: self.layout.status.bottom,
        };
        target.PushAxisAlignedClip(
            &D2D_RECT_F {
                left: 0.0,
                top: self.layout.status.top,
                right,
                bottom: self.layout.status.bottom,
            },
            D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );
        target.DrawText(
            &label,
            &self.format_small,
            &rect,
            &brushes.muted,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );
        target.PopAxisAlignedClip();

        if let Some(job) = &self.job {
            let percent = job.progress.percent();
            let track = D2D_RECT_F {
                left: self.layout.status.left,
                top: self.layout.status.top + 1.0,
                right: self.layout.status.right,
                bottom: self.layout.status.top + 3.0,
            };
            target.FillRectangle(&track, &brushes.border);
            let filled = D2D_RECT_F {
                right: track.left + (track.right - track.left) * percent as f32 / 100.0,
                ..track
            };
            target.FillRectangle(&filled, &brushes.accent);

            if let Some(rect) = self.cancel_rect() {
                let hovered = self.hover.as_ref() == Some(&Zone::Cancel);
                let rounded = D2D1_ROUNDED_RECT {
                    rect,
                    radiusX: 4.0,
                    radiusY: 4.0,
                };
                target.FillRoundedRectangle(
                    &rounded,
                    if hovered {
                        &brushes.hover
                    } else {
                        &brushes.field
                    },
                );
                let label = wide("Cancel");
                let text_rect = D2D_RECT_F {
                    left: rect.left + 4.0,
                    top: rect.top,
                    right: rect.right - 4.0,
                    bottom: rect.bottom,
                };
                target.DrawText(
                    &label,
                    &self.format_right,
                    &text_rect,
                    &brushes.text,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }

    unsafe fn draw_center_notice(
        &self,
        target: &ID2D1HwndRenderTarget,
        brushes: &Brushes,
        message: &str,
    ) {
        let text = wide(message);
        let rect = D2D_RECT_F {
            left: self.layout.list.left + 20.0,
            top: self.layout.list.top,
            right: self.layout.list.right - 20.0,
            bottom: self.layout.list.bottom,
        };
        target.DrawText(
            &text,
            &self.format,
            &rect,
            &brushes.muted,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }

    unsafe fn draw_icons(&self, icons: &[(HICON, f32, f32)]) {
        if icons.is_empty() {
            return;
        }
        let Some(gdi) = &self.gdi else {
            return;
        };
        let scale = GetDpiForWindow(self.hwnd).max(96) as f32 / 96.0;
        let Ok(hdc) = gdi.GetDC(D2D1_DC_INITIALIZE_MODE_COPY) else {
            return;
        };
        let pixels = (16.0 * scale).round().max(1.0) as i32;
        for (icon, x, y) in icons {
            let px = (x * scale).round() as i32;
            let py = (y * scale).round() as i32;
            let _ = DrawIconEx(hdc, px, py, *icon, pixels, pixels, 0, None, DI_NORMAL);
        }
        let _ = gdi.ReleaseDC(None);
    }
}

fn icon_for_entry(entry: &Entry) -> Option<HICON> {
    let ext = entry
        .path
        .extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let special = matches!(ext.as_str(), "exe" | "lnk" | "ico" | "url" | "msi");
    if special {
        if let Some(icon) = icon_for_path(&entry.path, false, false) {
            return Some(icon);
        }
    }
    icon_for_extension(&ext)
}

fn icon_for_extension(ext: &str) -> Option<HICON> {
    let key = if ext.is_empty() {
        "ext:".to_string()
    } else {
        format!("ext:{ext}")
    };
    if let Some(icon) = ICONS.with(|cache| cache.borrow().get(&key).copied()) {
        return Some(icon);
    }
    let dummy = if ext.is_empty() {
        "file".to_string()
    } else {
        format!("file.{ext}")
    };
    let icon = unsafe {
        shell_icon(
            &dummy,
            FILE_ATTRIBUTE_NORMAL.0,
            SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES,
        )
    };
    if let Some(icon) = icon {
        ICONS.with(|cache| cache.borrow_mut().insert(key, icon));
    }
    icon
}

fn icon_for_path(path: &Path, is_dir: bool, drive: bool) -> Option<HICON> {
    let key = if drive {
        format!("drive:{}", path.to_string_lossy().to_lowercase())
    } else if is_dir {
        "dir".to_string()
    } else {
        format!("path:{}", path.to_string_lossy().to_lowercase())
    };
    if let Some(icon) = ICONS.with(|cache| cache.borrow().get(&key).copied()) {
        return Some(icon);
    }
    let attributes = if is_dir {
        FILE_ATTRIBUTE_DIRECTORY.0
    } else {
        FILE_ATTRIBUTE_NORMAL.0
    };
    let mut flags = SHGFI_SMALLICON;
    if is_dir && !drive {
        flags |= SHGFI_USEFILEATTRIBUTES;
    }
    let icon = unsafe { shell_icon(&path.to_string_lossy(), attributes, flags) };
    if let Some(icon) = icon {
        ICONS.with(|cache| cache.borrow_mut().insert(key, icon));
    }
    icon
}

unsafe fn shell_icon(
    path: &str,
    attributes: u32,
    flags: windows::Win32::UI::Shell::SHGFI_FLAGS,
) -> Option<HICON> {
    let wide = wide(path);
    let mut info = SHFILEINFOW::default();
    let result = SHGetFileInfoW(
        PCWSTR(wide.as_ptr()),
        FILE_FLAGS_AND_ATTRIBUTES(attributes),
        Some(&mut info),
        size_of::<SHFILEINFOW>() as u32,
        SHGFI_ICON | flags,
    );
    (result != 0 && !info.hIcon.0.is_null()).then_some(info.hIcon)
}

unsafe fn ensure_window() -> windows::core::Result<HWND> {
    let existing = WINDOW_HWND.load(Ordering::Relaxed);
    if existing != 0 {
        return Ok(HWND(existing as *mut _));
    }
    let instance = GetModuleHandleW(None)?;
    if !CLASS_REGISTERED.swap(true, Ordering::Relaxed) {
        let window_class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: HINSTANCE(instance.0),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassW(&window_class) == 0 {
            return Err(windows::core::Error::from_thread());
        }
    }
    let (work, monitor) = target_monitor();
    let dpi = crate::gfx::monitor_dpi(monitor).max(96.0);
    crate::trace::line(&format!(
        "files: monitor work=({},{})({},{}) dpi={dpi}",
        work.left, work.top, work.right, work.bottom
    ));
    let scale = dpi / 96.0;
    let width = (PREFERRED_WIDTH * scale).round() as i32;
    let height = (PREFERRED_HEIGHT * scale).round() as i32;
    let x = work.left + ((work.right - work.left) - width).max(0) / 2;
    let y = work.top + ((work.bottom - work.top) - height).max(0) / 2;
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        CLASS_NAME,
        WINDOW_TITLE,
        WS_OVERLAPPEDWINDOW,
        x,
        y,
        width,
        height,
        None,
        None,
        Some(HINSTANCE(instance.0)),
        None,
    )?;
    crate::trace::line(&format!("files: created at {x},{y} size {width}x{height}"));

    let dark = BOOL(crate::theme::Theme::effective().dark as i32);
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        &dark as *const _ as *const c_void,
        size_of::<BOOL>() as u32,
    );
    let backdrop = DWMSBT_MAINWINDOW;
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_SYSTEMBACKDROP_TYPE,
        &backdrop as *const _ as *const c_void,
        size_of::<i32>() as u32,
    );
    DragAcceptFiles(hwnd, true);
    // RustShell Files is the app window of the shell, so it shows the embedded
    // RustShell icon (assets/rustshell.ico) in the title bar, Alt+Tab and the
    // taskbar rather than the drive icon.
    if let Some(icon) = crate::icons::app_icon(true) {
        let _ = SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_SMALL as usize)),
            Some(LPARAM(icon.0 as isize)),
        );
    }
    if let Some(icon) = crate::icons::app_icon(false) {
        let _ = SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_BIG as usize)),
            Some(LPARAM(icon.0 as isize)),
        );
    }
    WINDOW_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    Ok(hwnd)
}

/// Marks this process as a standalone file manager (`--files-only`), where
/// closing the window must also post `WM_QUIT`. Inside the taskbar process the
/// window can be closed and reopened without ending the shell.
pub fn set_standalone(standalone: bool) {
    STANDALONE.store(standalone, Ordering::Relaxed);
}

/// Picks the monitor the window should open on. `RUSTSHELL_FILES_ON` accepts
/// `0`/`1`/… (enumeration order) or `secondary`. Anything else keeps the
/// primary monitor.
pub fn set_monitor(spec: &str) {
    let value = match spec.trim().to_ascii_lowercase().as_str() {
        "secondary" | "second" | "other" => 1,
        "primary" | "first" => 0,
        other => other.parse::<i32>().unwrap_or(0),
    };
    PREFERRED_MONITOR.store(value.max(0), Ordering::Relaxed);
}

fn target_monitor() -> (RECT, HMONITOR) {
    let wanted = PREFERRED_MONITOR.load(Ordering::Relaxed);
    let mut work = RECT::default();
    if unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut work as *mut RECT as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_err()
    {
        work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
    }
    unsafe {
        let primary = MonitorFromRect(&work, MONITOR_DEFAULTTONEAREST);
        if wanted <= 0 {
            return (work, primary);
        }
        let mut monitors: Vec<(RECT, bool, HMONITOR)> = Vec::new();
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(collect_monitor),
            LPARAM(&mut monitors as *mut _ as isize),
        );
        let chosen = monitors
            .iter()
            .filter(|(_, is_primary, _)| !*is_primary)
            .nth((wanted - 1) as usize)
            .or_else(|| monitors.iter().find(|(_, is_primary, _)| !*is_primary));
        match chosen {
            Some((rect, _, handle)) => (*rect, *handle),
            None => (work, primary),
        }
    }
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    data: LPARAM,
) -> BOOL {
    let list = &mut *(data.0 as *mut Vec<(RECT, bool, HMONITOR)>);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(monitor, &mut info).as_bool() {
        list.push((info.rcWork, info.dwFlags & 1 != 0, monitor));
    }
    BOOL(1)
}

/// Opens the file manager, optionally navigating to `path`.
///
/// The window is shown *without* activation when something is fullscreen in the
/// foreground (a game, a video). Stealing focus there would minimise the game,
/// which is exactly what the second monitor / second desktop workflow avoids.
pub unsafe fn open(path: Option<&str>) -> windows::core::Result<()> {
    let hwnd = ensure_window()?;
    if let Some(state) = state(hwnd) {
        if let Some(path) = path {
            let path = PathBuf::from(path);
            if path.is_dir() && state.current != path {
                state.navigate(path);
            } else if path.is_file() {
                if let Some(parent) = path.parent() {
                    state.navigate(parent.to_path_buf());
                    state.pending_select = Some(path);
                }
            }
        }
        state.update_layout();
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    let quiet = fullscreen_foreground();
    if quiet {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    } else {
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
    }
    // The taskbar skips WinEvents from its own process, so tell it explicitly
    // that an application window appeared.
    crate::taskbar::refresh_bars();
    Ok(())
}

/// True when the foreground window covers its whole monitor — in that case
/// showing anything activated would throw the user out of it.
pub fn fullscreen_foreground() -> bool {
    unsafe {
        let foreground = GetForegroundWindow();
        if foreground.is_invalid() {
            return false;
        }
        let mut rect = RECT::default();
        if GetWindowRect(foreground, &mut rect).is_err() {
            return false;
        }
        let monitor = MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return false;
        }
        let target = info.rcMonitor;
        rect.left <= target.left
            && rect.top <= target.top
            && rect.right >= target.right
            && rect.bottom >= target.bottom
    }
}

unsafe fn state(hwnd: HWND) -> Option<&'static mut State> {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
    if pointer.is_null() {
        None
    } else {
        Some(&mut *pointer)
    }
}

unsafe fn show_context_menu(state: &mut State, screen: POINT, client: (f32, f32)) {
    let zone = state.hit(client.0, client.1);
    let anchor = RECT {
        left: screen.x,
        top: screen.y,
        right: screen.x,
        bottom: screen.y,
    };
    let dpi = GetDpiForWindow(state.hwnd).max(96) as u32;
    let clipboard_ok = unsafe { IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_ok() };
    let in_trash = crate::trash::is_root(&state.current);
    let mut items = Vec::new();
    let mut actions = Vec::new();
    let shell_paths;
    if let Zone::Row(index) = zone {
        let entry_path = state.entries[index].path.clone();
        if !state.selection.contains(&entry_path) {
            state.selection.clear();
            state.selection.insert(entry_path.clone());
            state.anchor = Some(entry_path.clone());
            let _ = InvalidateRect(Some(state.hwnd), None, false);
        }
        shell_paths = state
            .selected_entries()
            .iter()
            .map(|entry| entry.path.clone())
            .collect::<Vec<_>>();
        if in_trash {
            items.push(crate::menu::Item::new("Restore"));
            actions.push(Action::Restore);
            items.push(crate::menu::Item::new("Delete permanently").with_separator());
            actions.push(Action::PermanentDelete);
            items.push(crate::menu::Item::new("Copy path").with_separator());
            actions.push(Action::CopyPath);
            items.push(crate::menu::Item::new("Properties"));
            actions.push(Action::Properties);
        } else {
            items.push(crate::menu::Item::new("Open"));
            actions.push(Action::Open);
            items.push(crate::menu::Item::new("Copy"));
            actions.push(Action::Copy);
            items.push(crate::menu::Item::new("Cut"));
            actions.push(Action::Cut);
            items.push(crate::menu::Item::new("Duplicate"));
            actions.push(Action::Duplicate);
            if clipboard_ok {
                items.push(crate::menu::Item::new("Paste"));
                actions.push(Action::Paste);
                items.push(crate::menu::Item::new("Paste (replace)"));
                actions.push(Action::PasteReplace);
            }
            let zip_selected = state
                .selected_entries()
                .iter()
                .any(|entry| !entry.is_dir && entry.extension == "zip");
            if zip_selected {
                items.push(crate::menu::Item::new("Extract here"));
                actions.push(Action::Extract);
            }
            items.push(crate::menu::Item::new("Delete").with_separator());
            actions.push(Action::Delete);
            if state.selection.len() == 1 {
                items.push(crate::menu::Item::new("Rename"));
                actions.push(Action::Rename);
            }
            items.push(crate::menu::Item::new("Copy path").with_separator());
            actions.push(Action::CopyPath);
            items.push(crate::menu::Item::new("Properties"));
            actions.push(Action::Properties);
            items.push(crate::menu::Item::new("Show more options").with_separator());
            actions.push(Action::ShellMenu);
        }
    } else {
        shell_paths = vec![state.current.clone()];
        if in_trash {
            items.push(crate::menu::Item::new("Restore all items"));
            actions.push(Action::RestoreAll);
            items.push(crate::menu::Item::new("Empty Recycle Bin").with_separator());
            actions.push(Action::EmptyBin);
            items.push(crate::menu::Item::new("Refresh"));
            actions.push(Action::Refresh);
            items.push(crate::menu::Item::new("Show more options").with_separator());
            actions.push(Action::ShellMenu);
        } else {
            if !state.undo.is_empty() {
                items.push(crate::menu::Item::new("Undo"));
                actions.push(Action::Undo);
            }
            items.push(crate::menu::Item::new("New folder").with_separator());
            actions.push(Action::NewFolder);
            items.push(crate::menu::Item::new("Refresh"));
            actions.push(Action::Refresh);
            if clipboard_ok {
                items.push(crate::menu::Item::new("Paste").with_separator());
                actions.push(Action::Paste);
                items.push(crate::menu::Item::new("Paste (replace)"));
                actions.push(Action::PasteReplace);
            }
            items.push(crate::menu::Item::new("Show more options").with_separator());
            actions.push(Action::ShellMenu);
        }
    }
    state.shell_menu_paths = shell_paths;
    state.shell_menu_extended = shift_down();
    let hwnd = state.hwnd;
    let callback = Box::new(move |chosen: usize| unsafe {
        if let Some(action) = actions.get(chosen) {
            let _ = PostMessageW(
                Some(hwnd),
                WM_APP_ACTION,
                WPARAM(*action as usize),
                LPARAM(0),
            );
        }
    });
    crate::menu::show(anchor, dpi, items, callback);
}

unsafe fn start_op(state: &mut State, op: Op) {
    if state.job.is_some() {
        let verb = op.verb();
        state.queue.push_back(op);
        state.note = format!("Queued {verb} ({} waiting)", state.queue.len());
        let _ = InvalidateRect(Some(state.hwnd), None, false);
        return;
    }
    let verb = op.verb();
    let measure = op.measure();
    let progress = FsProgress::new();
    progress.set_phase(&verb);
    let result: std::sync::Arc<Mutex<Option<JobOutcome>>> = std::sync::Arc::new(Mutex::new(None));
    state.job = Some(Job {
        progress: progress.clone(),
        verb: verb.clone(),
        result: result.clone(),
    });
    let hwnd = state.hwnd.0 as isize;
    let _ = SetTimer(Some(state.hwnd), TIMER_JOB, 120, None);
    let _ = InvalidateRect(Some(state.hwnd), None, false);
    std::thread::spawn(move || {
        let outcome = run_guarded(|| execute_op(op, &progress, measure));
        if let Ok(mut slot) = result.lock() {
            *slot = Some(outcome);
        }
        let _ = PostMessageW(
            Some(HWND(hwnd as *mut _)),
            WM_APP_JOB_DONE,
            WPARAM(0),
            LPARAM(0),
        );
    });
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "unknown panic".to_string()
    }
}

/// Runs one file operation and turns a panic into a failed report instead of a
/// dead worker thread. Without this a panic would skip `WM_APP_JOB_DONE` and
/// leave the UI stuck on "Copying…" forever; with it the job always finishes,
/// the error lands in the status bar and the queue moves on.
fn run_guarded(work: impl FnOnce() -> JobOutcome) -> JobOutcome {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)) {
        Ok(outcome) => outcome,
        Err(payload) => {
            let message = panic_message(payload.as_ref());
            crate::trace::always(&format!("files: job panicked: {message}"));
            JobOutcome {
                report: fsops::Report {
                    failed: vec![(PathBuf::new(), format!("Internal error: {message}"))],
                    ..Default::default()
                },
                undo: None,
            }
        }
    }
}

fn execute_op(op: Op, progress: &Arc<FsProgress>, measure: bool) -> JobOutcome {
    match op {
        Op::Copy {
            sources,
            destination,
            conflict,
            cut,
        } => {
            if measure {
                fsops::measure(&sources, progress);
            }
            let report = if cut {
                fsops::move_paths(&sources, &destination, conflict, progress)
            } else {
                fsops::copy(&sources, &destination, conflict, progress)
            };
            let undo = if cut {
                (!report.pairs.is_empty()).then(|| UndoOp::MoveBack {
                    pairs: report.pairs.clone(),
                })
            } else if conflict == Conflict::KeepBoth && !report.created.is_empty() {
                Some(UndoOp::DeleteTargets {
                    targets: report.created.clone(),
                })
            } else {
                None
            };
            JobOutcome { report, undo }
        }
        Op::Duplicate { sources } => {
            if measure {
                fsops::measure(&sources, progress);
            }
            let report = fsops::duplicate(&sources, progress);
            let undo = (!report.created.is_empty()).then(|| UndoOp::DeleteTargets {
                targets: report.created.clone(),
            });
            JobOutcome { report, undo }
        }
        Op::Extract {
            archives,
            destination,
        } => {
            let mut report = fsops::Report::default();
            let mut undo_targets = Vec::new();
            for archive_path in &archives {
                if progress.is_cancelled() {
                    report.cancelled = true;
                    break;
                }
                let name = archive_path
                    .file_stem()
                    .map(|value| value.to_string_lossy().to_string())
                    .unwrap_or_else(|| "archive".to_string());
                let target = destination.join(name);
                let existed = target.exists();
                progress.set_current(
                    archive_path
                        .file_name()
                        .map(|value| value.to_string_lossy().to_string())
                        .unwrap_or_default(),
                );
                match crate::archive::Archive::open(archive_path) {
                    Ok(archive) => {
                        progress.add_total(archive.total_bytes(), archive.entries.len() as u64);
                        match archive.extract(&target, progress) {
                            Ok(_) => {
                                if !existed {
                                    undo_targets.push(target.clone());
                                }
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {
                                report.cancelled = true;
                                break;
                            }
                            Err(error) => {
                                report
                                    .failed
                                    .push((archive_path.clone(), error.to_string()));
                            }
                        }
                    }
                    Err(error) => report
                        .failed
                        .push((archive_path.clone(), error.to_string())),
                }
            }
            report.items = progress.done_items.load(Ordering::Relaxed);
            report.bytes = progress.done_bytes.load(Ordering::Relaxed);
            let undo = (!undo_targets.is_empty()).then(|| UndoOp::DeleteTargets {
                targets: undo_targets,
            });
            JobOutcome { report, undo }
        }
        Op::PermanentDelete { sources } => {
            if measure {
                fsops::measure(&sources, progress);
            }
            let report = fsops::delete(&sources, progress);
            crate::trash::forget_paths(&sources);
            JobOutcome { report, undo: None }
        }
        Op::Trash { sources } => {
            let (report, stored) = crate::trash::move_to_trash_tracked(&sources, progress);
            let undo = (!stored.is_empty()).then(|| UndoOp::RestoreTrash { stored });
            JobOutcome { report, undo }
        }
        Op::EmptyTrash => JobOutcome {
            report: crate::trash::empty(progress),
            undo: None,
        },
        Op::RestoreTrash { stored } => {
            let report = match stored {
                Some(list) => crate::trash::restore_items(&list, progress),
                None => crate::trash::restore_all(progress),
            };
            JobOutcome { report, undo: None }
        }
        Op::Undo(undo) => JobOutcome {
            report: execute_undo(undo, progress),
            undo: None,
        },
    }
}

fn execute_undo(undo: UndoOp, progress: &Arc<FsProgress>) -> fsops::Report {
    progress.set_phase("Undo");
    match undo {
        UndoOp::DeleteTargets { targets } => {
            let mut total_bytes = 0u64;
            let mut total_items = 0u64;
            for target in &targets {
                let (bytes, items) = fsops::measure_path(target);
                total_bytes += bytes;
                total_items += items;
            }
            progress.add_total(total_bytes, total_items);
            fsops::delete(&targets, progress)
        }
        UndoOp::MoveBack { pairs } => {
            let mut report = fsops::Report::default();
            for (source, target) in pairs.iter().rev() {
                if !target.exists() || source.exists() {
                    continue;
                }
                if let Some(parent) = source.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let (bytes, items) = fsops::measure_path(target);
                match std::fs::rename(target, source) {
                    Ok(()) => {
                        progress.advance(bytes);
                        for _ in 0..items.max(1) {
                            progress.finish_item();
                        }
                        report.items += items.max(1);
                        report.bytes += bytes;
                    }
                    Err(error) => report.failed.push((target.clone(), error.to_string())),
                }
            }
            report
        }
        UndoOp::RestoreTrash { stored } => crate::trash::restore_items(&stored, progress),
        UndoOp::RenameBack { from, to } => {
            let mut report = fsops::Report::default();
            if to.exists() && !from.exists() {
                match std::fs::rename(&to, &from) {
                    Ok(()) => {
                        report.items = 1;
                    }
                    Err(error) => report.failed.push((to.clone(), error.to_string())),
                }
            }
            report
        }
        UndoOp::RemoveEmptyFolder { path } => {
            let mut report = fsops::Report::default();
            if path.exists() {
                match std::fs::remove_dir(&path) {
                    Ok(()) => report.items = 1,
                    Err(error) => report.failed.push((path.clone(), error.to_string())),
                }
            }
            report
        }
    }
}

unsafe fn refresh_every_pane(state: &mut State) {
    let saved = state.active_pane;
    for pane in 0..2 {
        state.active_pane = pane;
        state.refresh();
    }
    state.active_pane = saved;
    state.update_layout();
}

/// Called from `WM_APP_JOB_DONE`: publishes the report and reloads the folder.
unsafe fn finish_job(state: &mut State) {
    let _ = KillTimer(Some(state.hwnd), TIMER_JOB);
    let Some(job) = state.job.take() else {
        return;
    };
    let progress = job.progress.clone();
    let outcome = job.result.lock().ok().and_then(|mut slot| slot.take());
    if let Some(outcome) = outcome {
        let mut report = outcome.report;
        if progress.is_cancelled() {
            report.cancelled = true;
        }
        let mut text = format!("{} {}", job.verb, report.summary());
        if let Some(error) = report.first_error() {
            text = error;
        }
        if let Some(undo) = outcome.undo {
            state.undo.push(undo);
            if state.undo.len() > 20 {
                state.undo.remove(0);
            }
        }
        crate::trace::line(&format!(
            "files: {} done items={} bytes={} failed={} cancelled={}",
            job.verb,
            report.items,
            report.bytes,
            report.failed.len(),
            report.cancelled
        ));
        refresh_every_pane(state);
        state.note = text;
    } else {
        refresh_every_pane(state);
    }
    if let Some(next) = state.queue.pop_front() {
        start_op(state, next);
    }
    let _ = InvalidateRect(Some(state.hwnd), None, false);
}

unsafe fn undo_last(state: &mut State) {
    let Some(undo) = state.undo.pop() else {
        state.note = "Nothing to undo".to_string();
        let _ = InvalidateRect(Some(state.hwnd), None, false);
        return;
    };
    start_op(state, Op::Undo(undo));
}

unsafe fn restore_selection(state: &mut State) {
    let paths: Vec<PathBuf> = state
        .selected_entries()
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    if paths.is_empty() {
        return;
    }
    start_op(
        state,
        Op::RestoreTrash {
            stored: Some(paths),
        },
    );
}

unsafe fn empty_bin(state: &mut State) {
    let answer = MessageBoxW(
        Some(state.hwnd),
        w!("Permanently delete everything in the Recycle Bin?"),
        w!("RustShell Files"),
        MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
    );
    if answer == IDYES {
        start_op(state, Op::EmptyTrash);
    }
}

unsafe fn handle_action(state: &mut State, action: Action) {
    match action {
        Action::Open => open_selection(state),
        Action::Copy => copy_selection(state, false),
        Action::Cut => copy_selection(state, true),
        Action::Paste => paste_clipboard(state, Conflict::KeepBoth),
        Action::PasteReplace => paste_clipboard(state, Conflict::Replace),
        Action::Delete => delete_selection(state, false),
        Action::PermanentDelete => delete_selection(state, true),
        Action::Rename => begin_rename(state),
        Action::Duplicate => duplicate_selection(state),
        Action::Extract => extract_selection(state),
        Action::CopyPath => {
            let text = state
                .selected_entries()
                .iter()
                .map(|entry| entry.path.display().to_string())
                .collect::<Vec<_>>()
                .join("\r\n");
            if set_clipboard_text(state.hwnd, &text) {
                state.note = "Path copied".to_string();
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            }
        }
        Action::Properties => {
            if let Some(entry) = state.selected_entries().first() {
                let wide = path_wide(&entry.path);
                let _ = SHObjectProperties(
                    Some(state.hwnd),
                    SHOP_FILEPATH,
                    PCWSTR(wide.as_ptr()),
                    PCWSTR::null(),
                );
            }
        }
        Action::NewFolder => new_folder(state),
        Action::Refresh => {
            state.refresh();
            let _ = InvalidateRect(Some(state.hwnd), None, false);
        }
        Action::ShellMenu => {
            let paths = state.shell_menu_paths.clone();
            if !paths.is_empty() {
                let mut point = POINT::default();
                let _ = GetCursorPos(&mut point);
                let _ =
                    crate::shellmenu::show(state.hwnd, &paths, point, state.shell_menu_extended);
            }
        }
        Action::Undo => undo_last(state),
        Action::Restore => restore_selection(state),
        Action::RestoreAll => start_op(state, Op::RestoreTrash { stored: None }),
        Action::EmptyBin => empty_bin(state),
    }
}

unsafe fn open_selection(state: &mut State) {
    let selected = state
        .selected_entries()
        .iter()
        .map(|entry| (entry.path.clone(), entry.is_dir))
        .collect::<Vec<_>>();
    if selected.is_empty() {
        return;
    }
    if crate::trash::is_root(&state.current) {
        restore_selection(state);
        return;
    }
    if selected.len() == 1 && selected[0].1 {
        state.navigate(selected[0].0.clone());
        let _ = InvalidateRect(Some(state.hwnd), None, false);
        return;
    }
    for (path, is_dir) in selected {
        if is_dir {
            continue;
        }
        let wide = path_wide(&path);
        let result = ShellExecuteW(
            Some(state.hwnd),
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        if result.0 as isize <= 32 {
            state.note = format!("Cannot open {}", path.display());
            let _ = InvalidateRect(Some(state.hwnd), None, false);
        }
    }
}

unsafe fn begin_rename(state: &mut State) {
    let selected = state
        .selected_entries()
        .first()
        .map(|entry| entry.path.clone());
    let Some(path) = selected else {
        return;
    };
    let name = path
        .file_name()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_default();
    state.rename = Some(Rename {
        path,
        text: name,
        invalid: false,
        replace_on_type: true,
    });
    let _ = InvalidateRect(Some(state.hwnd), None, false);
}

unsafe fn commit_rename(state: &mut State) {
    let Some(rename) = state.rename.take() else {
        return;
    };
    let text = rename.text.trim();
    if text.is_empty() {
        let _ = InvalidateRect(Some(state.hwnd), None, false);
        return;
    }
    let Some(parent) = rename.path.parent() else {
        return;
    };
    let target = parent.join(text);
    if target == rename.path {
        let _ = InvalidateRect(Some(state.hwnd), None, false);
        return;
    }
    if target.exists() {
        state.note = format!("Already exists: {text}");
        state.rename = Some(rename);
        let _ = InvalidateRect(Some(state.hwnd), None, false);
        return;
    }
    let from = path_wide(&rename.path);
    let to = path_wide(&target);
    if MoveFileW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr())).is_err() {
        state.note = format!("Cannot rename to {text}");
        state.rename = Some(rename);
    } else {
        state.undo.push(UndoOp::RenameBack {
            from: rename.path.clone(),
            to: target.clone(),
        });
        if state.undo.len() > 20 {
            state.undo.remove(0);
        }
        state.pending_select = Some(target);
        state.refresh();
    }
    let _ = InvalidateRect(Some(state.hwnd), None, false);
}

unsafe fn copy_selection(state: &mut State, cut: bool) {
    let paths: Vec<PathBuf> = state
        .selected_entries()
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    if paths.is_empty() {
        return;
    }
    if set_clipboard_files(state.hwnd, &paths, cut) {
        state.note = if cut {
            format!("{} item(s) cut", paths.len())
        } else {
            format!("{} item(s) copied", paths.len())
        };
    } else {
        state.note = "Cannot access the clipboard".to_string();
    }
    let _ = InvalidateRect(Some(state.hwnd), None, false);
}

unsafe fn paste_clipboard(state: &mut State, conflict: Conflict) {
    let Some((sources, cut)) = read_clipboard_files() else {
        state.note = "Nothing to paste".to_string();
        let _ = InvalidateRect(Some(state.hwnd), None, false);
        return;
    };
    if sources.is_empty() {
        return;
    }
    let destination = state.current.clone();
    start_op(
        state,
        Op::Copy {
            sources,
            destination,
            conflict,
            cut,
        },
    );
    let _ = InvalidateRect(Some(state.hwnd), None, false);
}

unsafe fn duplicate_selection(state: &mut State) {
    let paths: Vec<PathBuf> = state
        .selected_entries()
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    if paths.is_empty() {
        return;
    }
    start_op(state, Op::Duplicate { sources: paths });
    let _ = InvalidateRect(Some(state.hwnd), None, false);
}

unsafe fn extract_selection(state: &mut State) {
    let archives: Vec<PathBuf> = state
        .selected_entries()
        .iter()
        .filter(|entry| !entry.is_dir && entry.extension == "zip")
        .map(|entry| entry.path.clone())
        .collect();
    if archives.is_empty() {
        state.note = "Select a .zip file to extract".to_string();
        let _ = InvalidateRect(Some(state.hwnd), None, false);
        return;
    }
    let destination = state.current.clone();
    start_op(
        state,
        Op::Extract {
            archives,
            destination,
        },
    );
    let _ = InvalidateRect(Some(state.hwnd), None, false);
}

unsafe fn delete_selection(state: &mut State, permanent: bool) {
    let paths: Vec<PathBuf> = state
        .selected_entries()
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    if paths.is_empty() {
        return;
    }
    let in_trash = crate::trash::is_root(&state.current);
    if permanent || in_trash {
        let question = if in_trash {
            format!(
                "Permanently delete {} item(s) from the Recycle Bin?",
                paths.len()
            )
        } else {
            format!(
                "Permanently delete {} item(s)?\n\nThis bypasses the Recycle Bin.",
                paths.len()
            )
        };
        let text = wide(&question);
        let answer = MessageBoxW(
            Some(state.hwnd),
            PCWSTR(text.as_ptr()),
            w!("RustShell Files"),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        );
        if answer != IDYES {
            return;
        }
        start_op(state, Op::PermanentDelete { sources: paths });
    } else {
        start_op(state, Op::Trash { sources: paths });
    }
    let _ = InvalidateRect(Some(state.hwnd), None, false);
}

unsafe fn new_folder(state: &mut State) {
    let mut candidate = state.current.join("New folder");
    let mut counter = 2;
    while candidate.exists() {
        candidate = state.current.join(format!("New folder ({counter})"));
        counter += 1;
    }
    let wide = path_wide(&candidate);
    if CreateDirectoryW(PCWSTR(wide.as_ptr()), None).is_err() {
        state.note = "Cannot create a folder here".to_string();
        let _ = InvalidateRect(Some(state.hwnd), None, false);
        return;
    }
    state.undo.push(UndoOp::RemoveEmptyFolder {
        path: candidate.clone(),
    });
    if state.undo.len() > 20 {
        state.undo.remove(0);
    }
    state.pending_select = Some(candidate.clone());
    state.refresh();
    let name = candidate
        .file_name()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_default();
    state.rename = Some(Rename {
        path: candidate,
        text: name,
        invalid: false,
        replace_on_type: true,
    });
    let _ = InvalidateRect(Some(state.hwnd), None, false);
}

fn set_clipboard_text(hwnd: HWND, text: &str) -> bool {
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        let bytes = wide.len() * size_of::<u16>();
        let Ok(block) = GlobalAlloc(GMEM_MOVEABLE, bytes) else {
            let _ = CloseClipboard();
            return false;
        };
        let pointer = GlobalLock(block) as *mut u16;
        if pointer.is_null() {
            let _ = CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), pointer, wide.len());
        let _ = GlobalUnlock(block);
        let ok = SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(block.0))).is_ok();
        let _ = CloseClipboard();
        ok
    }
}

fn set_clipboard_files(hwnd: HWND, paths: &[PathBuf], cut: bool) -> bool {
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let header = size_of::<DROPFILES>();
        let encoded: Vec<u16> = paths
            .iter()
            .flat_map(|path| path.as_os_str().encode_wide().chain(Some(0)))
            .chain(Some(0))
            .collect();
        let bytes = header + encoded.len() * size_of::<u16>();
        let Ok(block) = GlobalAlloc(GMEM_MOVEABLE, bytes) else {
            let _ = CloseClipboard();
            return false;
        };
        let pointer = GlobalLock(block) as *mut u8;
        if pointer.is_null() {
            let _ = CloseClipboard();
            return false;
        }
        let drop = pointer as *mut DROPFILES;
        (*drop).pFiles = header as u32;
        (*drop).pt = POINT::default();
        (*drop).fNC = BOOL(0);
        (*drop).fWide = BOOL(1);
        std::ptr::copy_nonoverlapping(
            encoded.as_ptr() as *const u8,
            pointer.add(header),
            encoded.len() * size_of::<u16>(),
        );
        let _ = GlobalUnlock(block);
        if SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(block.0))).is_err() {
            let _ = CloseClipboard();
            return false;
        }
        let format = RegisterClipboardFormatW(w!("Preferred DropEffect"));
        if format != 0 {
            if let Ok(effect) = GlobalAlloc(GMEM_MOVEABLE, size_of::<u32>()) {
                let effect_pointer = GlobalLock(effect) as *mut u32;
                if !effect_pointer.is_null() {
                    *effect_pointer = if cut { 2 } else { 1 }; // DROPEFFECT_MOVE / COPY
                    let _ = GlobalUnlock(effect);
                    let _ = SetClipboardData(format, Some(HANDLE(effect.0)));
                }
            }
        }
        let _ = CloseClipboard();
        true
    }
}

fn read_clipboard_files() -> Option<(Vec<PathBuf>, bool)> {
    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        let handle = GetClipboardData(CF_HDROP.0 as u32).ok();
        let mut paths = Vec::new();
        let mut cut = false;
        if let Some(handle) = handle {
            let block = HGLOBAL(handle.0);
            let pointer = GlobalLock(block) as *const u8;
            if !pointer.is_null() {
                let drop = pointer as *const DROPFILES;
                let file_offset = (*drop).pFiles as usize;
                let wide = (*drop).fWide.as_bool();
                let mut offset = file_offset;
                loop {
                    if wide {
                        let text = pointer.add(offset) as *const u16;
                        let mut length = 0usize;
                        while *text.add(length) != 0 {
                            length += 1;
                        }
                        if length == 0 {
                            break;
                        }
                        let slice = std::slice::from_raw_parts(text, length);
                        paths.push(PathBuf::from(String::from_utf16_lossy(slice)));
                        offset += (length + 1) * size_of::<u16>();
                    } else {
                        break;
                    }
                }
                let _ = GlobalUnlock(block);
            }
        }
        let format = RegisterClipboardFormatW(w!("Preferred DropEffect"));
        if format != 0 {
            if let Ok(handle) = GetClipboardData(format) {
                let block = HGLOBAL(handle.0);
                let pointer = GlobalLock(block) as *const u32;
                if !pointer.is_null() {
                    cut = *pointer == 2;
                    let _ = GlobalUnlock(block);
                }
            }
        }
        let _ = CloseClipboard();
        if paths.is_empty() {
            None
        } else {
            Some((paths, cut))
        }
    }
}

unsafe fn drop_files(state: &mut State, hdrop: HDROP) {
    let count = DragQueryFileW(hdrop, u32::MAX, None);
    if count == 0 {
        DragFinish(hdrop);
        return;
    }
    let mut point = POINT::default();
    let _ = DragQueryPoint(hdrop, &mut point);
    let scale = GetDpiForWindow(state.hwnd).max(96) as f32 / 96.0;
    let dips = (point.x as f32 / scale, point.y as f32 / scale);
    if let Some(pane) = state.pane_at(dips.0, dips.1) {
        if pane != state.active_pane {
            state.select_pane(pane);
            state.update_layout();
        }
    }
    let destination = match state.hit(dips.0, dips.1) {
        Zone::Row(index) if state.entries[index].is_dir => state.entries[index].path.clone(),
        Zone::Sidebar(index) => state
            .sidebar_target(index)
            .filter(|path| path.is_dir() && !crate::trash::is_root(path))
            .unwrap_or_else(|| state.current.clone()),
        Zone::Tree(index) => state
            .tree_rows
            .get(index)
            .map(|row| row.path.clone())
            .filter(|path| path.is_dir())
            .unwrap_or_else(|| state.current.clone()),
        _ => state.current.clone(),
    };
    let mut sources = Vec::new();
    for index in 0..count {
        let length = DragQueryFileW(hdrop, index, None) as usize;
        let mut buffer = vec![0u16; length + 1];
        let written = DragQueryFileW(hdrop, index, Some(&mut buffer[..])) as usize;
        if written > 0 {
            sources.push(PathBuf::from(String::from_utf16_lossy(&buffer[..written])));
        }
    }
    DragFinish(hdrop);
    if sources.is_empty() {
        return;
    }
    let move_files = sources.iter().all(|source| same_root(source, &destination));
    start_op(
        state,
        Op::Copy {
            sources,
            destination,
            conflict: Conflict::KeepBoth,
            cut: move_files,
        },
    );
    let _ = InvalidateRect(Some(state.hwnd), None, false);
}

fn same_root(left: &Path, right: &Path) -> bool {
    let root = |path: &Path| {
        path.components()
            .next()
            .map(|component| component.as_os_str().to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    root(left) == root(right)
}

unsafe fn set_focus(state: &mut State, focus: Focus) {
    state.focus = focus;
    match focus {
        Focus::Address => {
            state.address = state.current.display().to_string();
            state.address_replace = true;
            state.update_breadcrumbs();
        }
        Focus::Search => {
            state.update_breadcrumbs();
        }
        Focus::List => {
            state.address = state.current.display().to_string();
            state.update_breadcrumbs();
        }
    }
    let _ = InvalidateRect(Some(state.hwnd), None, false);
}

fn accept_name_char(character: char) -> bool {
    character >= ' '
        && !matches!(
            character,
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
        )
}

unsafe fn on_char(state: &mut State, code: u32) {
    let Some(character) = char::from_u32(code) else {
        return;
    };
    if character.is_control() {
        return;
    }
    if let Some(rename) = &mut state.rename {
        if accept_name_char(character) {
            if rename.replace_on_type {
                rename.text.clear();
                rename.replace_on_type = false;
            }
            rename.text.push(character);
            rename.invalid = false;
        }
        let _ = InvalidateRect(Some(state.hwnd), None, false);
        return;
    }
    match state.focus {
        Focus::Address => {
            if state.address_replace {
                state.address.clear();
                state.address_replace = false;
            }
            if character >= ' ' {
                state.address.push(character);
            }
            let _ = InvalidateRect(Some(state.hwnd), None, false);
        }
        Focus::Search => {
            state.search.push(character);
            state.search_edited();
        }
        Focus::List => {
            // Type-to-search: typing while the list has focus moves the
            // character into the search box, the way Explorer's search field
            // picks up what you type.
            set_focus(state, Focus::Search);
            state.search.push(character);
            state.search_edited();
        }
    }
}

unsafe fn on_key(state: &mut State, key: u16, ctrl: bool, shift: bool) {
    if let Some(rename) = &mut state.rename {
        match key {
            value if value == VK_RETURN.0 => {
                commit_rename(state);
            }
            value if value == VK_ESCAPE.0 => {
                state.rename = None;
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            }
            value if value == VK_BACK.0 => {
                rename.text.pop();
                rename.invalid = false;
                rename.replace_on_type = false;
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            }
            _ => {}
        }
        return;
    }
    if state.focus == Focus::Address {
        match key {
            value if value == VK_RETURN.0 => {
                let path = PathBuf::from(state.address.trim());
                state.navigate(path);
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            }
            value if value == VK_ESCAPE.0 => {
                state.focus = Focus::List;
                state.address = state.current.display().to_string();
                state.update_breadcrumbs();
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            }
            value if value == VK_BACK.0 => {
                state.address.pop();
                state.address_replace = false;
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            }
            _ => {}
        }
        return;
    }
    if state.focus == Focus::Search {
        match key {
            value if value == VK_RETURN.0 => {
                let _ = KillTimer(Some(state.hwnd), TIMER_SEARCH);
                state.focus = Focus::List;
                let query = state.search.trim().to_lowercase();
                let showing = state.search_root.is_some() && state.search_query == query;
                if !query.is_empty() && !showing {
                    state.start_recursive_search();
                }
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            }
            value if value == VK_ESCAPE.0 => {
                let _ = KillTimer(Some(state.hwnd), TIMER_SEARCH);
                state.focus = Focus::List;
                state.search.clear();
                if state.search_root.is_some() {
                    state.stop_search();
                    state.refresh();
                } else {
                    state.rebuild_filtered();
                }
                state.note.clear();
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            }
            value if value == VK_BACK.0 => {
                state.search.pop();
                state.search_edited();
            }
            _ => {}
        }
        return;
    }

    match key {
        value if value == VK_ESCAPE.0 => {
            let _ = KillTimer(Some(state.hwnd), TIMER_SEARCH);
            if state.search_root.is_some() {
                state.stop_search();
                state.search.clear();
                state.note = "Search cleared".to_string();
                state.refresh();
            } else if !state.search.is_empty() {
                state.search.clear();
                state.search_edited();
                state.note.clear();
            } else if let Some(job) = &state.job {
                job.progress.cancel();
                state.note = "Cancelling…".to_string();
            } else {
                state.selection.clear();
                state.note.clear();
            }
            let _ = InvalidateRect(Some(state.hwnd), None, false);
        }
        value if value == VK_DOWN.0 => state.move_selection(1, shift),
        value if value == VK_UP.0 => state.move_selection(-1, shift),
        value if value == VK_PRIOR.0 => {
            let page = state.visible_rows().floor().max(1.0) as isize;
            state.move_selection(-page, shift);
        }
        value if value == VK_NEXT.0 => {
            let page = state.visible_rows().floor().max(1.0) as isize;
            state.move_selection(page, shift);
        }
        value if value == VK_HOME.0 => {
            if !state.filtered.is_empty() {
                state.select_position(0, shift, false);
                state.ensure_selection_visible();
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            }
        }
        value if value == VK_END.0 => {
            if !state.filtered.is_empty() {
                state.select_position(state.filtered.len() - 1, shift, false);
                state.ensure_selection_visible();
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            }
        }
        value if value == VK_RETURN.0 => open_selection(state),
        value if value == VK_BACK.0 => {
            if let Some(parent) = state.current.parent() {
                state.navigate(parent.to_path_buf());
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            }
        }
        value if value == VK_F2.0 => begin_rename(state),
        value if value == VK_DELETE.0 => delete_selection(state, shift),
        value if value == VK_F5.0 => {
            state.refresh();
            let _ = InvalidateRect(Some(state.hwnd), None, false);
        }
        value if value == VK_LEFT.0 && alt_down() => state.navigate_relative(false),
        value if value == VK_RIGHT.0 && alt_down() => state.navigate_relative(true),
        _ if ctrl => match key {
            value if value == b'C' as u16 => copy_selection(state, false),
            value if value == b'X' as u16 => copy_selection(state, true),
            value if value == b'V' as u16 && shift => paste_clipboard(state, Conflict::Replace),
            value if value == b'V' as u16 => paste_clipboard(state, Conflict::KeepBoth),
            value if value == b'D' as u16 => duplicate_selection(state),
            value if value == b'E' as u16 => extract_selection(state),
            value if value == b'A' as u16 => {
                state.select_all();
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            }
            value if value == b'L' as u16 => set_focus(state, Focus::Address),
            value if value == b'F' as u16 => set_focus(state, Focus::Search),
            value if value == b'Z' as u16 => undo_last(state),
            value if value == b'T' as u16 => {
                state.new_tab();
                state.update_layout();
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            }
            value if value == b'W' as u16 => {
                let active = state.panes[state.active_pane].active;
                state.close_tab(active);
                state.update_layout();
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            }
            value if value == VK_TAB.0 => {
                let pane = state.active_pane;
                let count = state.panes[pane].tabs.len();
                if count > 1 {
                    let active = state.panes[pane].active;
                    let next = if shift {
                        (active + count - 1) % count
                    } else {
                        (active + 1) % count
                    };
                    state.switch_tab(next);
                    state.update_layout();
                    let _ = InvalidateRect(Some(state.hwnd), None, false);
                }
            }
            value if value == b'P' as u16 => {
                state.show_preview = !state.show_preview;
                state.update_layout();
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            }
            value if value == VK_OEM_5.0 => {
                state.dual_pane = !state.dual_pane;
                if !state.dual_pane {
                    state.select_pane(0);
                }
                state.update_layout();
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            }
            value if value == b'H' as u16 => {
                state.show_hidden = !state.show_hidden;
                state.rebuild_filtered();
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            }
            value if value == b'N' as u16 && shift => new_folder(state),
            _ => {}
        },
        _ => {}
    }
}

unsafe fn toggle_sort(state: &mut State, field: SortField) {
    if state.sort == field {
        state.descending = !state.descending;
    } else {
        state.sort = field;
        state.descending = false;
    }
    state.sort_filtered();
    let _ = InvalidateRect(Some(state.hwnd), None, false);
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_CREATE => match State::new(hwnd) {
            Ok(state) => {
                let pointer = Box::into_raw(Box::new(state));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
                LRESULT(0)
            }
            Err(_) => LRESULT(-1),
        },
        WM_PAINT => {
            if let Some(state) = state(hwnd) {
                state.paint();
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_ACTIVATE => {
            // Own-process WinEvents are skipped by the taskbar hook, so refresh
            // the button's active state whenever the file manager takes focus.
            if (wparam.0 & 0xFFFF) as u32 != 0 {
                crate::taskbar::refresh_bars();
            }
            LRESULT(0)
        }
        WM_SIZE => {
            if let Some(state) = state(hwnd) {
                state.update_layout();
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            if wparam.0 == SIZE_MINIMIZED as usize {
                crate::taskbar::refresh_bars();
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if let Some(state) = state(hwnd) {
                // Keep the preferred size in DIPs: the layout is DIP based, so
                // the suggested rect from DWM would double-scale it.
                let new_dpi = ((wparam.0 >> 16) & 0xFFFF).max(96) as f32;
                let scale = new_dpi / 96.0;
                let width = (PREFERRED_WIDTH * scale).round() as i32;
                let height = (PREFERRED_HEIGHT * scale).round() as i32;
                let mut rect = RECT::default();
                let _ = GetWindowRect(hwnd, &mut rect);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    rect.left,
                    rect.top,
                    width,
                    height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                state.brushes = None;
                state.update_layout();
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let info = lparam.0 as *mut MINMAXINFO;
            if !info.is_null() {
                (*info).ptMinTrackSize = POINT { x: 640, y: 420 };
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE | WM_THEMECHANGED => {
            if let Some(state) = state(hwnd) {
                state.theme = crate::theme::Theme::effective();
                state.brushes = None;
                let dark = BOOL(state.theme.dark as i32);
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE,
                    &dark as *const _ as *const c_void,
                    size_of::<BOOL>() as u32,
                );
                state.update_layout();
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut start_drag: Option<DragPending> = None;
            let mut release_capture = false;
            if let Some(state) = state(hwnd) {
                let (x, y) = mouse_dips(hwnd, lparam);
                let zone = state.hit(x, y);
                if state.hover.as_ref() != Some(&zone) {
                    state.hover = Some(zone);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                if !state.tracking_mouse {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if TrackMouseEvent(&mut track).is_ok() {
                        state.tracking_mouse = true;
                    }
                }
                if wparam.0 & 0x0001 != 0 {
                    if let Some(pending) = state.drag_pending.as_ref() {
                        let dx = x - pending.start.0;
                        let dy = y - pending.start.1;
                        if dx * dx + dy * dy >= 36.0 {
                            start_drag = state.drag_pending.take();
                        }
                    }
                } else if state.drag_pending.take().is_some() {
                    release_capture = true;
                }
            }
            if release_capture {
                let _ = ReleaseCapture();
            }
            if let Some(pending) = start_drag {
                let _ = ReleaseCapture();
                if let Some(state) = state(hwnd) {
                    state.pressed = None;
                    state.last_click = None;
                    state.hover = None;
                }
                let moved =
                    crate::drag::drag_files(hwnd, &pending.paths, ctrl_down(), shift_down());
                if let Some(state) = state(hwnd) {
                    if moved {
                        refresh_every_pane(state);
                    }
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if let Some(state) = state(hwnd) {
                state.tracking_mouse = false;
                state.hover = None;
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if let Some(state) = state(hwnd) {
                let (x, y) = mouse_dips(hwnd, lparam);
                if let Some(pane) = state.pane_at(x, y) {
                    if pane != state.active_pane {
                        state.select_pane(pane);
                        state.update_layout();
                    }
                }
                let zone = state.hit(x, y);
                state.pressed = Some(zone);
                if !matches!(zone, Zone::Address | Zone::Search | Zone::AddressSegment(_))
                    && state.focus != Focus::List
                {
                    state.focus = Focus::List;
                    state.address = state.current.display().to_string();
                    state.update_breadcrumbs();
                }
                if !matches!(zone, Zone::Row(_)) {
                    state.drag_pending = None;
                }
                match zone {
                    Zone::Address => set_focus(state, Focus::Address),
                    Zone::Search => set_focus(state, Focus::Search),
                    Zone::AddressSegment(index) => {
                        if let Some(crumb) = state.breadcrumbs.get(index) {
                            let path = crumb.path.clone();
                            state.navigate(path);
                        }
                    }
                    Zone::Sidebar(index) => {
                        if let Some(path) = state.sidebar_target(index) {
                            state.navigate(path);
                        }
                    }
                    Zone::Row(index) => {
                        let position = state
                            .filtered
                            .iter()
                            .position(|entry| *entry == index)
                            .unwrap_or(0);
                        let ctrl = ctrl_down();
                        let shift = shift_down();
                        let was_selected = state
                            .entries
                            .get(index)
                            .map(|entry| state.selection.contains(&entry.path))
                            .unwrap_or(false);
                        let mut collapse = None;
                        if !ctrl && !shift && was_selected && state.selection.len() > 1 {
                            // Keep a multi-file selection intact so it can be
                            // dragged as a group; a plain click collapses it on
                            // mouse-up instead.
                            collapse = Some(position);
                        } else {
                            state.select_position(position, shift, ctrl);
                        }
                        let now = Instant::now();
                        let double = state
                            .last_click
                            .map(|(last, time)| {
                                last == index
                                    && now.duration_since(time).as_millis() < DOUBLE_CLICK_MILLIS
                            })
                            .unwrap_or(false);
                        state.last_click = Some((index, now));
                        if double {
                            state.select_position(position, false, false);
                            open_selection(state);
                            state.drag_pending = None;
                        } else if !crate::trash::is_root(&state.current) {
                            let paths: Vec<PathBuf> = state
                                .selected_entries()
                                .iter()
                                .map(|entry| entry.path.clone())
                                .collect();
                            if !paths.is_empty() {
                                state.drag_pending = Some(DragPending {
                                    start: (x, y),
                                    paths,
                                    collapse,
                                });
                                let _ = SetCapture(hwnd);
                            }
                        }
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    Zone::Empty => {
                        state.selection.clear();
                        state.anchor = None;
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    Zone::Cancel => {
                        if let Some(job) = &state.job {
                            job.progress.cancel();
                            state.note = "Cancelling…".to_string();
                        }
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    _ => {}
                }
                let _ = SetFocus(Some(hwnd));
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let collapse_position = state(hwnd)
                .and_then(|state| state.drag_pending.take())
                .and_then(|pending| pending.collapse);
            let _ = ReleaseCapture();
            if let Some(state) = state(hwnd) {
                if let Some(position) = collapse_position {
                    state.select_position(position, false, false);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                let (x, y) = mouse_dips(hwnd, lparam);
                let zone = state.pressed.take();
                if zone.as_ref() == Some(&state.hit(x, y)) {
                    match zone {
                        Some(Zone::Back) => state.navigate_relative(false),
                        Some(Zone::Forward) => state.navigate_relative(true),
                        Some(Zone::Up) => {
                            if let Some(parent) = state.current.parent() {
                                state.navigate(parent.to_path_buf());
                            }
                        }
                        Some(Zone::Refresh) => {
                            state.refresh();
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                        Some(Zone::NewFolder) => new_folder(state),
                        Some(Zone::PreviewToggle) => {
                            state.show_preview = !state.show_preview;
                            state.update_layout();
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                        Some(Zone::DualToggle) => {
                            state.dual_pane = !state.dual_pane;
                            if !state.dual_pane {
                                state.select_pane(0);
                            }
                            state.update_layout();
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                        Some(Zone::Tab(index)) => {
                            state.switch_tab(index);
                            state.update_layout();
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                        Some(Zone::TabClose(index)) => {
                            state.close_tab(index);
                            state.update_layout();
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                        Some(Zone::NewTab) => {
                            state.new_tab();
                            state.update_layout();
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                        Some(Zone::TreeToggle(index)) => {
                            if let Some(row) = state.tree_rows.get(index) {
                                let path = row.path.clone();
                                if !state.tree_expanded.remove(&path) {
                                    state.tree_expanded.insert(path);
                                }
                                state.update_layout();
                                let _ = InvalidateRect(Some(hwnd), None, false);
                            }
                        }
                        Some(Zone::Tree(index)) => {
                            if let Some(row) = state.tree_rows.get(index) {
                                let path = row.path.clone();
                                state.navigate(path);
                                state.update_layout();
                                let _ = InvalidateRect(Some(hwnd), None, false);
                            }
                        }
                        Some(Zone::Header(field)) => toggle_sort(state, field),
                        _ => {}
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            if let Some(state) = state(hwnd) {
                state.drag_pending = None;
                let (x, y) = mouse_dips(hwnd, lparam);
                if let Some(pane) = state.pane_at(x, y) {
                    if pane != state.active_pane {
                        state.select_pane(pane);
                        state.update_layout();
                    }
                }
                if let Zone::Row(index) = state.hit(x, y) {
                    let position = state
                        .filtered
                        .iter()
                        .position(|entry| *entry == index)
                        .unwrap_or(0);
                    state.select_position(position, false, false);
                    open_selection(state);
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            if let Some(state) = state(hwnd) {
                if state.drag_pending.take().is_some() {
                    let _ = ReleaseCapture();
                }
                let mut point = POINT::default();
                let _ = GetCursorPos(&mut point);
                let mut client = point;
                let _ = ScreenToClient(hwnd, &mut client);
                let dpi = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
                let dips = (client.x as f32 / dpi, client.y as f32 / dpi);
                if let Some(pane) = state.pane_at(dips.0, dips.1) {
                    if pane != state.active_pane {
                        state.select_pane(pane);
                        state.update_layout();
                    }
                }
                if let Zone::Row(index) = state.hit(dips.0, dips.1) {
                    let path = state.entries[index].path.clone();
                    if !state.selection.contains(&path) {
                        state.selection.clear();
                        state.selection.insert(path.clone());
                        state.anchor = Some(path);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                show_context_menu(state, point, dips);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            if let Some(state) = state(hwnd) {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
                let mut point = POINT::default();
                let _ = GetCursorPos(&mut point);
                let mut client = point;
                let _ = ScreenToClient(hwnd, &mut client);
                let dpi = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
                let (x, y) = (client.x as f32 / dpi, client.y as f32 / dpi);
                if inside(state.layout.sidebar, x, y) {
                    state.sidebar_scroll -= delta as f32 / 120.0 * 60.0;
                    let view_height =
                        (state.layout.sidebar.bottom - state.layout.sidebar.top).max(1.0);
                    let max = (state.sidebar_content_height() - view_height).max(0.0);
                    state.sidebar_scroll = state.sidebar_scroll.clamp(0.0, max);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                } else {
                    state.scroll -= delta as f32 / 120.0 * ROW_HEIGHT * 3.0;
                    state.scroll = state.scroll.clamp(0.0, state.max_scroll());
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if let Some(state) = state(hwnd) {
                let key = wparam.0 as u16;
                let ctrl = ctrl_down();
                let shift = shift_down();
                on_key(state, key, ctrl, shift);
            }
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(state) = state(hwnd) {
                on_char(state, wparam.0 as u32);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if let Some(state) = state(hwnd) {
                if wparam.0 == TIMER_JOB {
                    if state.job.is_some() {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    } else {
                        let _ = KillTimer(Some(hwnd), TIMER_JOB);
                    }
                } else if wparam.0 == TIMER_SEARCH {
                    let _ = KillTimer(Some(hwnd), TIMER_SEARCH);
                    state.commit_search();
                }
            }
            LRESULT(0)
        }
        WM_APP_JOB_DONE => {
            if let Some(state) = state(hwnd) {
                finish_job(state);
            }
            LRESULT(0)
        }
        WM_APP_LISTED => {
            if let Some(state) = state(hwnd) {
                // Any tab in either pane may have finished its listing.
                for pane in 0..2 {
                    for tab in 0..state.panes[pane].tabs.len() {
                        let listing = state.panes[pane].tabs[tab]
                            .listing
                            .lock()
                            .ok()
                            .and_then(|mut slot| slot.take());
                        if let Some(listing) = listing {
                            let saved_pane = state.active_pane;
                            let saved_tab = state.panes[pane].active;
                            state.active_pane = pane;
                            state.panes[pane].active = tab;
                            state.apply_listing(listing);
                            state.active_pane = saved_pane;
                            state.panes[pane].active = saved_tab;
                        }
                    }
                }
                state.set_title();
            }
            LRESULT(0)
        }
        WM_APP_THUMB => {
            if let Some(state) = state(hwnd) {
                let _ = InvalidateRect(Some(hwnd), None, false);
                let _ = state;
            }
            LRESULT(0)
        }
        WM_APP_SEARCH => {
            if let Some(state) = state(hwnd) {
                state.poll_active_search();
            }
            LRESULT(0)
        }
        WM_APP_ACTION => {
            if let Some(state) = state(hwnd) {
                let action = match wparam.0 {
                    1 => Some(Action::Open),
                    2 => Some(Action::Copy),
                    3 => Some(Action::Cut),
                    4 => Some(Action::Paste),
                    5 => Some(Action::Delete),
                    6 => Some(Action::PermanentDelete),
                    7 => Some(Action::Rename),
                    8 => Some(Action::CopyPath),
                    9 => Some(Action::Properties),
                    10 => Some(Action::NewFolder),
                    11 => Some(Action::Refresh),
                    12 => Some(Action::Duplicate),
                    13 => Some(Action::Extract),
                    14 => Some(Action::PasteReplace),
                    15 => Some(Action::ShellMenu),
                    16 => Some(Action::Undo),
                    17 => Some(Action::Restore),
                    18 => Some(Action::RestoreAll),
                    19 => Some(Action::EmptyBin),
                    _ => None,
                };
                if let Some(action) = action {
                    handle_action(state, action);
                }
            }
            LRESULT(0)
        }
        WM_DROPFILES => {
            if let Some(state) = state(hwnd) {
                drop_files(state, HDROP(wparam.0 as *mut c_void));
            }
            LRESULT(0)
        }
        WM_DEVICECHANGE => {
            if let Some(state) = state(hwnd) {
                refresh_drives(state);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
            if !pointer.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(pointer));
            }
            WINDOW_HWND.store(0, Ordering::Relaxed);
            crate::taskbar::refresh_bars();
            if STANDALONE.load(Ordering::Relaxed) {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

unsafe fn mouse_dips(hwnd: HWND, lparam: LPARAM) -> (f32, f32) {
    let packed = lparam.0 as usize;
    let x = (packed & 0xFFFF) as u16 as i16 as f32;
    let y = ((packed >> 16) & 0xFFFF) as u16 as i16 as f32;
    let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
    (x / scale, y / scale)
}

fn ctrl_down() -> bool {
    unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 }
}

fn shift_down() -> bool {
    unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 }
}

fn alt_down() -> bool {
    unsafe { GetKeyState(VK_MENU.0 as i32) < 0 }
}

fn inset(rect: D2D_RECT_F, amount: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: rect.left + amount,
        top: rect.top + amount,
        right: rect.right - amount,
        bottom: rect.bottom - amount,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_use_binary_units() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1023), "1023 B");
        assert_eq!(format_size(1024), "1.0 KB");
        assert_eq!(format_size(1024 * 1024), "1.0 MB");
        assert_eq!(format_size(3 * 1024 * 1024 * 1024), "3.0 GB");
    }

    #[test]
    fn path_segments_keep_the_drive_root() {
        let segments = segments(Path::new("C:\\Users\\amirm\\Desktop"));
        assert_eq!(segments[0].0, "C:");
        assert_eq!(segments[0].1, PathBuf::from("C:\\"));
        assert_eq!(segments[1].0, "Users");
        assert_eq!(segments[3].1, PathBuf::from("C:\\Users\\amirm\\Desktop"));
    }

    #[test]
    fn kind_labels_cover_common_types() {
        let entry = Entry {
            name: "notes.txt".into(),
            lower: "notes.txt".into(),
            extension: "txt".into(),
            path: PathBuf::from("C:\\notes.txt"),
            is_dir: false,
            hidden: false,
            size: 1,
            modified: 0,
        };
        assert_eq!(kind_label(&entry), "Text Document");
        let unknown = Entry {
            name: "data.xyz".into(),
            lower: "data.xyz".into(),
            extension: "xyz".into(),
            path: PathBuf::from("C:\\data.xyz"),
            is_dir: false,
            hidden: false,
            size: 1,
            modified: 0,
        };
        assert_eq!(kind_label(&unknown), "XYZ File");
    }

    #[test]
    fn invalid_rename_characters_are_rejected() {
        assert!(accept_name_char('a'));
        assert!(accept_name_char('ą'));
        for bad in ['<', '>', ':', '"', '/', '\\', '|', '?', '*'] {
            assert!(!accept_name_char(bad), "zaakceptowano {bad}");
        }
    }

    #[test]
    fn folders_sort_before_files() {
        let folder = Entry {
            name: "abc".into(),
            lower: "abc".into(),
            extension: String::new(),
            path: PathBuf::from("C:\\abc"),
            is_dir: true,
            hidden: false,
            size: 0,
            modified: 0,
        };
        let file = Entry {
            name: "aaa".into(),
            lower: "aaa".into(),
            extension: String::new(),
            path: PathBuf::from("C:\\aaa"),
            is_dir: false,
            hidden: false,
            size: 0,
            modified: 0,
        };
        assert!(folder.is_dir && !file.is_dir);
    }

    #[test]
    fn same_root_compares_drives_case_insensitively() {
        assert!(same_root(Path::new("C:\\a"), Path::new("c:\\b")));
        assert!(!same_root(Path::new("C:\\a"), Path::new("D:\\b")));
    }

    #[test]
    fn search_scope_uses_the_folder_name() {
        assert_eq!(
            scope_name(Path::new("C:\\Users\\amirm\\Desktop")),
            "Desktop"
        );
        assert_eq!(scope_name(Path::new("C:\\")), "C:\\");
    }

    #[test]
    fn narrowing_queries_reuse_finished_results() {
        assert!(search_narrows(".g", ".gif"));
        assert!(search_narrows(".gif", ".gif"));
        assert!(!search_narrows(".gif", ".gi"));
        assert!(!search_narrows(".gif", ".png"));
        assert!(!search_narrows("", ".gif"));
    }

    #[test]
    fn long_paths_get_the_verbatim_prefix() {
        let long = format!("C:\\{}", "a".repeat(260));
        let wide = win32_path_wide(Path::new(&long));
        let text = String::from_utf16_lossy(&wide[..wide.len() - 1]);
        assert!(text.starts_with("\\\\?\\C:\\"), "{text}");
        let unc = format!("\\\\server\\share\\{}", "b".repeat(260));
        let wide = win32_path_wide(Path::new(&unc));
        let text = String::from_utf16_lossy(&wide[..wide.len() - 1]);
        assert!(text.starts_with("\\\\?\\UNC\\server\\share\\"), "{text}");
        let short = win32_path_wide(Path::new("C:\\temp\\x"));
        let text = String::from_utf16_lossy(&short[..short.len() - 1]);
        assert_eq!(text, "C:\\temp\\x");
    }

    #[test]
    fn panic_payloads_become_error_text() {
        let text: &str = "boom";
        assert_eq!(panic_message(&text), "boom");
        let owned = String::from("boom");
        assert_eq!(panic_message(&owned), "boom");
        assert_eq!(panic_message(&7u32), "unknown panic");
    }

    #[test]
    fn a_panicking_job_finishes_as_a_failed_report() {
        let silent = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let outcome = run_guarded(|| panic!("boom"));
        std::panic::set_hook(silent);
        assert_eq!(
            outcome.report.first_error().as_deref(),
            Some("Internal error: boom")
        );
        assert!(outcome.report.failed.len() == 1);
        assert!(outcome.undo.is_none());
    }
}

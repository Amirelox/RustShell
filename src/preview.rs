#![allow(unsafe_op_in_unsafe_fn)]

//! Image thumbnails (WIC) and text excerpts for the preview pane.
//!
//! Decoding is done on a single worker thread: the UI thread asks for
//! `(path, size)`, gets `None` until the result is cached, and receives
//! `WM_APP_THUMB` to repaint. That keeps a 50 MP photo from stalling a frame.
//! Decoded images are raw 32-bit BGRA (premultiplied), which Direct2D turns into
//! an `ID2D1Bitmap` on the UI thread with one call.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Foundation::{GENERIC_READ, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::PCWSTR;

/// Posted to the file manager window when a thumbnail finishes decoding.
pub const WM_APP_THUMB: u32 = WM_APP + 60;

const MAX_CACHE: usize = 600;

#[derive(Clone)]
pub struct ImageData {
    pub width: u32,
    pub height: u32,
    /// Premultiplied BGRA, `width * height * 4` bytes.
    pub pixels: Arc<Vec<u8>>,
}

type Key = (PathBuf, u32);

struct Request {
    hwnd: isize,
    key: Key,
}

static CACHE: OnceLock<Mutex<HashMap<Key, Arc<ImageData>>>> = OnceLock::new();
static PENDING: OnceLock<Mutex<HashSet<Key>>> = OnceLock::new();
static FAILED: OnceLock<Mutex<HashSet<Key>>> = OnceLock::new();
static SENDER: OnceLock<Mutex<Option<Sender<Request>>>> = OnceLock::new();

fn cache() -> &'static Mutex<HashMap<Key, Arc<ImageData>>> {
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn pending() -> &'static Mutex<HashSet<Key>> {
    PENDING.get_or_init(|| Mutex::new(HashSet::new()))
}

fn failed() -> &'static Mutex<HashSet<Key>> {
    FAILED.get_or_init(|| Mutex::new(HashSet::new()))
}

pub fn image_extension(extension: &str) -> bool {
    matches!(
        extension,
        "jpg" | "jpeg" | "png" | "bmp" | "gif" | "tif" | "tiff" | "webp" | "ico" | "jfif" | "avif"
    )
}

pub fn text_extension(extension: &str) -> bool {
    matches!(
        extension,
        "txt"
            | "md"
            | "rs"
            | "json"
            | "toml"
            | "yml"
            | "yaml"
            | "xml"
            | "csv"
            | "log"
            | "ini"
            | "cfg"
            | "conf"
            | "ps1"
            | "bat"
            | "cmd"
            | "py"
            | "js"
            | "mjs"
            | "ts"
            | "tsx"
            | "jsx"
            | "c"
            | "h"
            | "cpp"
            | "hpp"
            | "cs"
            | "java"
            | "go"
            | "html"
            | "htm"
            | "css"
            | "sql"
            | "sh"
            | "props"
            | "targets"
            | "cmake"
            | "lock"
            | "env"
            | "gitignore"
            | "editorconfig"
    )
}

/// Already decoded? Never blocks on the worker.
pub fn cached(path: &Path, max: u32) -> Option<Arc<ImageData>> {
    let key = (path.to_path_buf(), max);
    cache().lock().ok()?.get(&key).cloned()
}

#[allow(dead_code)]
pub fn is_failed(path: &Path, max: u32) -> bool {
    let key = (path.to_path_buf(), max);
    failed()
        .lock()
        .map(|set| set.contains(&key))
        .unwrap_or(false)
}

/// Queues decoding of `path` at `max` pixels on the longest side. Duplicate
/// requests are dropped; the window gets `WM_APP_THUMB` when the result lands.
pub fn request(hwnd: isize, path: &Path, max: u32) {
    if hwnd == 0 {
        return;
    }
    let key = (path.to_path_buf(), max);
    if cache()
        .lock()
        .map(|map| map.contains_key(&key))
        .unwrap_or(false)
    {
        return;
    }
    if failed()
        .lock()
        .map(|set| set.contains(&key))
        .unwrap_or(false)
    {
        return;
    }
    if !pending()
        .lock()
        .map(|mut set| set.insert(key.clone()))
        .unwrap_or(false)
    {
        return;
    }
    let sender = SENDER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Request>();
        std::thread::Builder::new()
            .name("rustshell-thumbs".into())
            .spawn(move || worker(rx))
            .ok();
        Mutex::new(Some(tx))
    });
    let send_failed = match sender.lock() {
        Ok(guard) => match guard.as_ref() {
            Some(tx) => tx
                .send(Request {
                    hwnd,
                    key: key.clone(),
                })
                .is_err(),
            None => true,
        },
        Err(_) => true,
    };
    if send_failed {
        if let Ok(mut set) = pending().lock() {
            set.remove(&key);
        }
    }
}

fn worker(rx: std::sync::mpsc::Receiver<Request>) {
    // WIC is COM; the worker needs its own apartment.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    while let Ok(request) = rx.recv() {
        let key = request.key.clone();
        let decoded = decode(&key.0, key.1);
        if let Ok(mut map) = cache().lock() {
            match decoded {
                Some(image) => {
                    if map.len() >= MAX_CACHE {
                        map.clear();
                    }
                    map.insert(key.clone(), Arc::new(image));
                }
                None => {
                    if let Ok(mut set) = failed().lock() {
                        set.insert(key.clone());
                    }
                }
            }
        }
        if let Ok(mut set) = pending().lock() {
            set.remove(&key);
        }
        unsafe {
            let _ = PostMessageW(
                Some(HWND(request.hwnd as *mut _)),
                WM_APP_THUMB,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
    unsafe {
        CoUninitialize();
    }
}

/// Scales the first frame so that neither side exceeds `max` and returns
/// premultiplied BGRA. One code path for thumbnails (48 px) and the preview
/// pane (320 px) — WIC does the downscaling with a good filter.
pub fn decode(path: &Path, max: u32) -> Option<ImageData> {
    unsafe { decode_inner(path, max) }
}

unsafe fn decode_inner(path: &Path, max: u32) -> Option<ImageData> {
    let factory: IWICImagingFactory =
        CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let decoder = factory
        .CreateDecoderFromFilename(
            PCWSTR(wide.as_ptr()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )
        .ok()?;
    let frame = decoder.GetFrame(0).ok()?;
    let mut width = 0u32;
    let mut height = 0u32;
    frame.GetSize(&mut width, &mut height).ok()?;
    if width == 0 || height == 0 {
        return None;
    }

    let (scaled_width, scaled_height) = if width <= max && height <= max {
        (width, height)
    } else if width >= height {
        let scaled = ((width as u64 * max as u64) / height as u64).max(1) as u32;
        (max, scaled)
    } else {
        let scaled = ((height as u64 * max as u64) / width as u64).max(1) as u32;
        (scaled, max)
    };

    let scaler = factory.CreateBitmapScaler().ok()?;
    let frame_source: &IWICBitmapSource = &frame;
    scaler
        .Initialize(
            frame_source,
            scaled_width,
            scaled_height,
            WICBitmapInterpolationModeFant,
        )
        .ok()?;

    let converter = factory.CreateFormatConverter().ok()?;
    let scaler_source: &IWICBitmapSource = &scaler;
    converter
        .Initialize(
            scaler_source,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .ok()?;

    let stride = scaled_width.checked_mul(4)?;
    let total = (stride as usize).checked_mul(scaled_height as usize)?;
    if total > 512 * 1024 * 1024 {
        return None;
    }
    let mut pixels = vec![0u8; total];
    converter
        .CopyPixels(std::ptr::null(), stride, &mut pixels)
        .ok()?;

    Some(ImageData {
        width: scaled_width,
        height: scaled_height,
        pixels: Arc::new(pixels),
    })
}

/// First lines of a text file, lossily decoded. Returns `None` for binary data
/// (a NUL byte) or files above 4 MB.
pub fn text_excerpt(path: &Path, max_lines: usize, max_chars: usize) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > 4 * 1024 * 1024 {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let mut buffer = vec![0u8; 65_536];
    let read = file.read(&mut buffer).ok()?;
    buffer.truncate(read);
    if buffer.is_empty() {
        return Some(String::new());
    }
    if buffer.contains(&0) {
        return None;
    }
    let control = buffer
        .iter()
        .filter(|byte| **byte < 0x09 || (**byte > 0x0D && **byte < 0x20))
        .count();
    if control * 20 > buffer.len() {
        return None;
    }
    let text = String::from_utf8_lossy(&buffer);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut excerpt = String::new();
    for line in text.lines().take(max_lines) {
        if !excerpt.is_empty() {
            excerpt.push('\n');
        }
        excerpt.push_str(line.trim_end_matches('\r'));
        if excerpt.len() >= max_chars {
            excerpt.truncate(max_chars);
            excerpt.push_str("\n…");
            break;
        }
    }
    Some(excerpt)
}

/// Reads image dimensions without decoding pixels (for the details line).
pub fn image_dimensions(path: &Path) -> Option<(u32, u32)> {
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let mut width = 0u32;
        let mut height = 0u32;
        frame.GetSize(&mut width, &mut height).ok()?;
        Some((width, height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_excerpt_reads_lines_and_stops_at_the_limit() {
        let path =
            std::env::temp_dir().join(format!("rustshell-preview-{}.txt", std::process::id()));
        std::fs::write(&path, "pierwsza\nądruga\nrzecia\nczwarta\n").unwrap();
        let excerpt = text_excerpt(&path, 2, 1000).unwrap();
        assert_eq!(excerpt, "pierwsza\nądruga");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn binary_files_have_no_text_preview() {
        let path =
            std::env::temp_dir().join(format!("rustshell-preview-bin-{}.dat", std::process::id()));
        std::fs::write(&path, [0u8, 1, 2, 3, 0, 255]).unwrap();
        assert!(text_excerpt(&path, 10, 1000).is_none());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn image_and_text_extensions_are_classified() {
        assert!(image_extension("png"));
        assert!(image_extension("JPG".to_lowercase().as_str()));
        assert!(!image_extension("txt"));
        assert!(text_extension("rs"));
        assert!(text_extension("md"));
        assert!(!text_extension("exe"));
    }
}

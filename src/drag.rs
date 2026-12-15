#![allow(unsafe_op_in_unsafe_fn)]

//! OLE drag source: dragging files out of RustShell Files into other
//! applications (browsers, Explorer, chat clients, …).
//!
//! Both COM objects are ours: `IDataObject` supplies `CF_HDROP` (the same
//! DROPFILES payload the shell puts on the clipboard) and `Preferred DropEffect`,
//! and `IDropSource` ends the drag on Escape or when the left button is released
//! and lets Windows draw the standard drag cursors. Because the data object is
//! independent of any shell namespace, it works for selections that span
//! folders (search results) too.

use std::mem::{ManuallyDrop, size_of};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::core::{BOOL, Error, HRESULT, implement, w};
use windows::Win32::Foundation::{
    DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, DV_E_FORMATETC,
    E_INVALIDARG, E_NOTIMPL, E_OUTOFMEMORY, GlobalFree, HWND, OLE_E_ADVISENOTSUPPORTED, POINT,
};
use windows::Win32::System::Com::{
    DATADIR_GET, DVASPECT_CONTENT, FORMATETC, IAdviseSink, IDataObject, IDataObject_Impl,
    IEnumFORMATETC, IEnumFORMATETC_Impl, IEnumSTATDATA, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE,
    DoDragDrop, IDropSource, IDropSource_Impl, ReleaseStgMedium,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::DROPFILES;

#[implement(IDropSource)]
struct FileDropSource;

impl IDropSource_Impl for FileDropSource_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            DRAGDROP_S_CANCEL
        } else if !keys.contains(MK_LBUTTON) {
            DRAGDROP_S_DROP
        } else {
            HRESULT(0)
        }
    }

    fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

fn error(code: HRESULT) -> Error {
    Error::from_hresult(code)
}

/// `CF_HDROP` and `Preferred DropEffect` are resolved once per process.
fn preferred_effect_format() -> u16 {
    static FORMAT: OnceLock<u16> = OnceLock::new();
    *FORMAT.get_or_init(|| unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) as u16 })
}

#[derive(Clone, Copy)]
struct SimpleFormat {
    cf: u16,
    aspect: u32,
    tymed: u32,
}

impl SimpleFormat {
    const CONTENT: Self = Self {
        cf: 0,
        aspect: DVASPECT_CONTENT.0 as u32,
        tymed: TYMED_HGLOBAL.0 as u32,
    };

    fn with_cf(cf: u16) -> Self {
        Self { cf, ..Self::CONTENT }
    }

    fn to_formatetc(self) -> FORMATETC {
        FORMATETC {
            cfFormat: self.cf,
            ptd: std::ptr::null_mut(),
            dwAspect: self.aspect,
            lindex: -1,
            tymed: self.tymed,
        }
    }
}

fn available_formats() -> Vec<SimpleFormat> {
    let mut formats = vec![SimpleFormat::with_cf(CF_HDROP.0)];
    let preferred = preferred_effect_format();
    if preferred != 0 {
        formats.push(SimpleFormat::with_cf(preferred));
    }
    formats
}

/// `IEnumFORMATETC` over the object's formats (CF_HDROP + Preferred DropEffect).
#[implement(IEnumFORMATETC)]
struct FormatEnumerator {
    formats: Vec<SimpleFormat>,
    index: AtomicUsize,
}

impl IEnumFORMATETC_Impl for FormatEnumerator_Impl {
    fn Next(&self, celt: u32, rgelt: *mut FORMATETC, pceltfetched: *mut u32) -> HRESULT {
        if celt > 0 && rgelt.is_null() {
            return E_INVALIDARG;
        }
        let start = self.index.load(Ordering::SeqCst);
        let mut fetched = 0usize;
        while (fetched as u32) < celt {
            let Some(format) = self.formats.get(start + fetched) else {
                break;
            };
            unsafe {
                rgelt.add(fetched).write(format.to_formatetc());
            }
            fetched += 1;
        }
        self.index.store(start + fetched, Ordering::SeqCst);
        if !pceltfetched.is_null() {
            unsafe {
                *pceltfetched = fetched as u32;
            }
        }
        if fetched as u32 == celt {
            HRESULT(0)
        } else {
            HRESULT(1)
        }
    }

    fn Skip(&self, celt: u32) -> windows::core::Result<()> {
        let current = self.index.load(Ordering::SeqCst);
        let next = current
            .saturating_add(celt as usize)
            .min(self.formats.len());
        self.index.store(next, Ordering::SeqCst);
        Ok(())
    }

    fn Reset(&self) -> windows::core::Result<()> {
        self.index.store(0, Ordering::SeqCst);
        Ok(())
    }

    fn Clone(&self) -> windows::core::Result<IEnumFORMATETC> {
        let cloned: IEnumFORMATETC = FormatEnumerator {
            formats: self.formats.clone(),
            index: AtomicUsize::new(self.index.load(Ordering::SeqCst)),
        }
        .into();
        Ok(cloned)
    }
}

/// File drag data object: `CF_HDROP` + `Preferred DropEffect`.
#[implement(IDataObject)]
struct FileDataObject {
    paths: Vec<PathBuf>,
    effect: Mutex<u32>,
}

impl FileDataObject {
    fn accepts(&self, format: &FORMATETC) -> bool {
        if format.cfFormat != CF_HDROP.0 && format.cfFormat != preferred_effect_format() {
            return false;
        }
        if format.dwAspect != DVASPECT_CONTENT.0 as u32 {
            return false;
        }
        if format.lindex != -1 && format.lindex != 0 {
            return false;
        }
        format.tymed & (TYMED_HGLOBAL.0 as u32) != 0
    }
}

impl IDataObject_Impl for FileDataObject_Impl {
    fn GetData(&self, pformatetcin: *const FORMATETC) -> windows::core::Result<STGMEDIUM> {
        if pformatetcin.is_null() {
            return Err(error(E_INVALIDARG));
        }
        let input = unsafe { &*pformatetcin };
        if !self.accepts(input) {
            return Err(error(DV_E_FORMATETC));
        }
        let block = if input.cfFormat == CF_HDROP.0 {
            hdrop_block(&self.paths)
        } else {
            let value = *self
                .effect
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            u32_block(value)
        };
        let block = block.ok_or_else(|| error(E_OUTOFMEMORY))?;
        Ok(STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: block },
            pUnkForRelease: ManuallyDrop::new(None),
        })
    }

    fn GetDataHere(
        &self,
        _pformatetc: *const FORMATETC,
        _pmedium: *mut STGMEDIUM,
    ) -> windows::core::Result<()> {
        Err(error(E_NOTIMPL))
    }

    fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
        if pformatetc.is_null() {
            return E_INVALIDARG;
        }
        let format = unsafe { &*pformatetc };
        if self.accepts(format) {
            HRESULT(0)
        } else {
            DV_E_FORMATETC
        }
    }

    fn GetCanonicalFormatEtc(
        &self,
        pformatectin: *const FORMATETC,
        pformatetcout: *mut FORMATETC,
    ) -> HRESULT {
        if pformatectin.is_null() || pformatetcout.is_null() {
            return E_INVALIDARG;
        }
        unsafe {
            *pformatetcout = std::ptr::read(pformatectin);
        }
        HRESULT(0)
    }

    fn SetData(
        &self,
        pformatetc: *const FORMATETC,
        pmedium: *const STGMEDIUM,
        frelease: BOOL,
    ) -> windows::core::Result<()> {
        if pformatetc.is_null() || pmedium.is_null() {
            return Err(error(E_INVALIDARG));
        }
        let format = unsafe { &*pformatetc };
        if format.cfFormat != preferred_effect_format() {
            return Err(error(DV_E_FORMATETC));
        }
        let medium = unsafe { &*pmedium };
        if medium.tymed != TYMED_HGLOBAL.0 as u32 {
            return Err(error(DV_E_FORMATETC));
        }
        let pointer = unsafe { GlobalLock(medium.u.hGlobal) } as *const u32;
        if pointer.is_null() {
            return Err(error(E_OUTOFMEMORY));
        }
        let value = unsafe { *pointer };
        let _ = unsafe { GlobalUnlock(medium.u.hGlobal) };
        *self
            .effect
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = value;
        if frelease.as_bool() {
            unsafe {
                ReleaseStgMedium(pmedium as *mut STGMEDIUM);
            }
        }
        Ok(())
    }

    fn EnumFormatEtc(&self, dwdirection: u32) -> windows::core::Result<IEnumFORMATETC> {
        if dwdirection != DATADIR_GET.0 as u32 {
            return Err(error(E_NOTIMPL));
        }
        let enumerator: IEnumFORMATETC = FormatEnumerator {
            formats: available_formats(),
            index: AtomicUsize::new(0),
        }
        .into();
        Ok(enumerator)
    }

    fn DAdvise(
        &self,
        _pformatetc: *const FORMATETC,
        _advf: u32,
        _padvsink: windows::core::Ref<IAdviseSink>,
    ) -> windows::core::Result<u32> {
        Err(error(OLE_E_ADVISENOTSUPPORTED))
    }

    fn DUnadvise(&self, _dwconnection: u32) -> windows::core::Result<()> {
        Err(error(E_NOTIMPL))
    }

    fn EnumDAdvise(&self) -> windows::core::Result<IEnumSTATDATA> {
        Err(error(E_NOTIMPL))
    }
}

/// Builds the `CF_HDROP` payload: a DROPFILES header followed by a
/// double-null-terminated list of wide paths.
fn hdrop_block(paths: &[PathBuf]) -> Option<windows::Win32::Foundation::HGLOBAL> {
    let header = size_of::<DROPFILES>();
    let encoded: Vec<u16> = paths
        .iter()
        .flat_map(|path| path.as_os_str().encode_wide().chain(Some(0)))
        .chain(Some(0))
        .collect();
    let bytes = header + encoded.len() * size_of::<u16>();
    let block = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) }.ok()?;
    let pointer = unsafe { GlobalLock(block) } as *mut u8;
    if pointer.is_null() {
        let _ = unsafe { GlobalFree(Some(block)) };
        return None;
    }
    unsafe {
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
    }
    Some(block)
}

fn u32_block(value: u32) -> Option<windows::Win32::Foundation::HGLOBAL> {
    let block = unsafe { GlobalAlloc(GMEM_MOVEABLE, size_of::<u32>()) }.ok()?;
    let pointer = unsafe { GlobalLock(block) } as *mut u32;
    if pointer.is_null() {
        let _ = unsafe { GlobalFree(Some(block)) };
        return None;
    }
    unsafe {
        *pointer = value;
        let _ = GlobalUnlock(block);
    }
    Some(block)
}

/// Starts an OLE file drag. `copy_modifier` (Ctrl) asks for a copy,
/// `move_modifier` (Shift) asks for a move; with neither the target decides
/// from its own rules (Explorer moves on the same volume, copies across
/// volumes). Returns true when the target reported `DROPEFFECT_MOVE`, meaning
/// it has taken responsibility for moving the files.
pub unsafe fn drag_files(
    hwnd: HWND,
    paths: &[PathBuf],
    copy_modifier: bool,
    move_modifier: bool,
) -> bool {
    if paths.is_empty() {
        return false;
    }
    let Some(data) = create_data_object(paths) else {
        crate::trace::line("drag: cannot build a data object for the selection");
        return false;
    };
    let preferred = if copy_modifier {
        DROPEFFECT_COPY
    } else if move_modifier {
        DROPEFFECT_MOVE
    } else {
        DROPEFFECT_COPY | DROPEFFECT_MOVE
    };
    set_preferred_effect(&data, preferred);

    let source: IDropSource = FileDropSource.into();
    let allowed = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
    let mut effect = DROPEFFECT_NONE;
    let result = DoDragDrop(&data, &source, allowed, &mut effect);
    let moved = result.is_ok() && effect == DROPEFFECT_MOVE;
    crate::trace::line(&format!(
        "drag: {} item(s) on {:?} -> effect 0x{:x} (hr 0x{:08x})",
        paths.len(),
        hwnd.0,
        effect.0,
        result.0
    ));
    moved
}

/// Builds a file data object for `paths`. Starts with the default effect
/// (`DROPEFFECT_COPY | DROPEFFECT_MOVE`); `drag_files` overrides it from the
/// Ctrl/Shift modifiers before the drag begins.
pub fn create_data_object(paths: &[PathBuf]) -> Option<IDataObject> {
    if paths.is_empty() {
        return None;
    }
    let object: IDataObject = FileDataObject {
        paths: paths.to_vec(),
        effect: Mutex::new((DROPEFFECT_COPY | DROPEFFECT_MOVE).0),
    }
    .into();
    Some(object)
}

/// Stores `Preferred DropEffect` on the data object so shell drop targets
/// (Explorer) know which operation the user asked for with Ctrl/Shift.
unsafe fn set_preferred_effect(data: &IDataObject, effect: DROPEFFECT) -> bool {
    let format = RegisterClipboardFormatW(w!("Preferred DropEffect"));
    if format == 0 {
        return false;
    }
    let Ok(block) = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of::<u32>()) else {
        return false;
    };
    let pointer = GlobalLock(block) as *mut u32;
    if pointer.is_null() {
        let _ = GlobalFree(Some(block));
        return false;
    }
    *pointer = effect.0;
    let _ = GlobalUnlock(block);
    let formatetc = FORMATETC {
        cfFormat: format as u16,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0 as u32,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    let medium = STGMEDIUM {
        tymed: TYMED_HGLOBAL.0 as u32,
        u: STGMEDIUM_0 { hGlobal: block },
        pUnkForRelease: ManuallyDrop::new(None),
    };
    // On success the data object takes ownership of the HGLOBAL; on failure
    // the caller still owns it.
    if data.SetData(&formatetc, &medium, true).is_err() {
        let _ = GlobalFree(Some(block));
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Ole::{CF_HDROP, OleInitialize, ReleaseStgMedium};
    use windows::Win32::UI::Shell::DROPFILES;

    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "rustshell-drag-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn data_object_exposes_all_paths_as_hdrop() {
        let root = scratch("hdrop");
        let first = root.join("first.txt");
        let second = root.join("second.txt");
        std::fs::write(&first, b"one").unwrap();
        std::fs::write(&second, b"two").unwrap();
        unsafe {
            let _ = OleInitialize(None);
            let data = create_data_object(&[first.clone(), second.clone()])
                .expect("shell data object");
            let format = FORMATETC {
                cfFormat: CF_HDROP.0,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0 as u32,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            };
            let mut medium = data.GetData(&format).expect("CF_HDROP from data object");
            assert_eq!(medium.tymed, TYMED_HGLOBAL.0 as u32);
            let pointer = GlobalLock(medium.u.hGlobal) as *const u8;
            assert!(!pointer.is_null());
            let drop = pointer as *const DROPFILES;
            assert!((*drop).fWide.as_bool(), "CF_HDROP must be wide");
            let mut cursor = pointer.add((*drop).pFiles as usize) as *const u16;
            let mut paths = Vec::new();
            loop {
                let mut length = 0usize;
                while *cursor.add(length) != 0 {
                    length += 1;
                }
                if length == 0 {
                    break;
                }
                let slice = std::slice::from_raw_parts(cursor, length);
                paths.push(String::from_utf16_lossy(slice));
                cursor = cursor.add(length + 1);
            }
            let _ = GlobalUnlock(medium.u.hGlobal);
            ReleaseStgMedium(&mut medium);
            assert_eq!(
                paths,
                vec![
                    first.to_string_lossy().to_string(),
                    second.to_string_lossy().to_string()
                ]
            );

            // Preferred DropEffect is stored and readable back.
            assert!(set_preferred_effect(&data, DROPEFFECT_COPY));
            let effect_format = RegisterClipboardFormatW(w!("Preferred DropEffect"));
            let effect_fetc = FORMATETC {
                cfFormat: effect_format as u16,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0 as u32,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            };
            let mut effect_medium = data
                .GetData(&effect_fetc)
                .expect("Preferred DropEffect");
            let effect_pointer = GlobalLock(effect_medium.u.hGlobal) as *const u32;
            assert!(!effect_pointer.is_null());
            assert_eq!(*effect_pointer, DROPEFFECT_COPY.0);
            let _ = GlobalUnlock(effect_medium.u.hGlobal);
            ReleaseStgMedium(&mut effect_medium);

            // A drop target can query and enumerate the offered formats.
            assert_eq!(data.QueryGetData(&format).0, 0);
            let unsupported = FORMATETC {
                cfFormat: 999,
                ..format
            };
            assert_ne!(data.QueryGetData(&unsupported).0, 0);
            let enumerator = data
                .EnumFormatEtc(DATADIR_GET.0 as u32)
                .expect("format enumerator");
            let mut formats = [FORMATETC::default(); 4];
            let mut fetched = 0u32;
            let _ = enumerator.Next(&mut formats, Some(&mut fetched));
            let codes: Vec<u16> = formats[..fetched as usize]
                .iter()
                .map(|format| format.cfFormat)
                .collect();
            assert!(codes.contains(&CF_HDROP.0), "{codes:?}");
            assert!(codes.contains(&(effect_format as u16)), "{codes:?}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_input_has_no_data_object() {
        assert!(create_data_object(&[]).is_none());
    }

    #[test]
    fn drop_source_cancels_on_escape_and_drops_when_the_button_is_released() {
        unsafe {
            let source: IDropSource = FileDropSource.into();
            assert_eq!(
                source
                    .QueryContinueDrag(true, MODIFIERKEYS_FLAGS(MK_LBUTTON.0))
                    .0,
                DRAGDROP_S_CANCEL.0
            );
            assert_eq!(
                source.QueryContinueDrag(false, MODIFIERKEYS_FLAGS(0)).0,
                DRAGDROP_S_DROP.0
            );
            assert_eq!(
                source
                    .QueryContinueDrag(false, MODIFIERKEYS_FLAGS(MK_LBUTTON.0))
                    .0,
                0
            );
            assert_eq!(
                source.GiveFeedback(DROPEFFECT_COPY).0,
                DRAGDROP_S_USEDEFAULTCURSORS.0
            );
        }
    }
}

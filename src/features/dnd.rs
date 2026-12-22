//! OLE drag and drop, clipboard transfer, shell thumbnails, and the image
//! format conversions the tray needs.
//!
//! Drops arrive on the UI thread (the window is an STA OLE drop target), so
//! the target just stashes what it extracted and posts `WM_APP_DRAG`.

use crate::features::media::{self, Art};
use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use windows::core::{implement, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::IPropertyBag2;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemServices::*;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_SHOWNORMAL, WM_APP};

pub const WM_APP_DRAG: u32 = WM_APP + 20;
pub const DRAG_LEAVE: usize = 0;
pub const DRAG_ENTER: usize = 1;
pub const DRAG_DROP: usize = 2;

const CF_UNICODETEXT: u16 = 13;
const CF_HDROP: u16 = 15;
const CF_DIB: u16 = 8;

/// Something dropped or pasted into the tray.
pub enum Incoming {
    Path { path: PathBuf, dir: bool },
    /// A virtual file we wrote to disk; its parent directory is ours.
    Owned(PathBuf),
    Text(String),
    Png(Vec<u8>),
}

thread_local! {
    static DROPPED: RefCell<Vec<Incoming>> = const { RefCell::new(Vec::new()) };
    /// Set while we are the drag source, so we don't accept our own drags.
    static SELF_DRAG: Cell<bool> = const { Cell::new(false) };
}

pub fn take_dropped() -> Vec<Incoming> {
    DROPPED.with(|d| std::mem::take(&mut *d.borrow_mut()))
}

fn cf(name: &str) -> u16 {
    let w = crate::sys::wide(name);
    unsafe { RegisterClipboardFormatW(PCWSTR(w.as_ptr())) as u16 }
}

fn fmt(cf: u16, tymed: TYMED, lindex: i32) -> FORMATETC {
    FORMATETC { cfFormat: cf, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex, tymed: tymed.0 as u32 }
}

fn has(obj: &IDataObject, cf: u16, tymed: TYMED) -> bool {
    unsafe { obj.QueryGetData(&fmt(cf, tymed, -1)) == S_OK }
}

unsafe fn global_bytes(h: HGLOBAL) -> Vec<u8> {
    let p = GlobalLock(h);
    if p.is_null() {
        return Vec::new();
    }
    let n = GlobalSize(h);
    let v = std::slice::from_raw_parts(p as *const u8, n).to_vec();
    let _ = GlobalUnlock(h);
    v
}

unsafe fn get_bytes(obj: &IDataObject, cf: u16, lindex: i32) -> Option<Vec<u8>> {
    let mut m = obj.GetData(&fmt(cf, TYMED(TYMED_HGLOBAL.0 | TYMED_ISTREAM.0), lindex)).ok()?;
    let out = if m.tymed == TYMED_HGLOBAL.0 as u32 {
        Some(global_bytes(m.u.hGlobal))
    } else if m.tymed == TYMED_ISTREAM.0 as u32 {
        (*m.u.pstm).as_ref().map(read_stream)
    } else {
        None
    };
    ReleaseStgMedium(&mut m);
    out
}

/// Reads an IStream from its current position to the end.
fn read_stream(s: &IStream) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let mut n = 0u32;
        let hr = unsafe { s.Read(buf.as_mut_ptr() as *mut _, buf.len() as u32, Some(&mut n)) };
        if n > 0 {
            out.extend_from_slice(&buf[..n as usize]);
        }
        if hr.is_err() || n == 0 {
            break;
        }
    }
    out
}

fn stream_all(s: &IStream) -> Vec<u8> {
    unsafe {
        let _ = s.Seek(0, STREAM_SEEK_SET, None);
    }
    read_stream(s)
}

unsafe fn read_hdrop(obj: &IDataObject) -> Option<Vec<PathBuf>> {
    let mut m = obj.GetData(&fmt(CF_HDROP, TYMED_HGLOBAL, -1)).ok()?;
    let h = HDROP(m.u.hGlobal.0);
    let n = DragQueryFileW(h, u32::MAX, None);
    let mut out = Vec::new();
    for i in 0..n {
        let len = DragQueryFileW(h, i, None) as usize;
        let mut buf = vec![0u16; len + 1];
        DragQueryFileW(h, i, Some(&mut buf));
        out.push(PathBuf::from(String::from_utf16_lossy(&buf[..len])));
    }
    ReleaseStgMedium(&mut m);
    Some(out)
}

static UNIQUE: AtomicU64 = AtomicU64::new(0);

/// A fresh folder under the tray directory for one materialized item.
pub fn new_item_dir(base: &Path) -> PathBuf {
    let n = UNIQUE.fetch_add(1, Ordering::Relaxed);
    let d = base.join(format!("{:x}-{n}", std::process::id()));
    let _ = std::fs::create_dir_all(&d);
    d
}

fn safe_name(s: &str) -> String {
    let n: String = s.chars().map(|c| if r#"<>:"/\|?*"#.contains(c) || c.is_control() { '_' } else { c }).collect();
    let n = n.trim().trim_end_matches('.').to_string();
    if n.is_empty() {
        "item".into()
    } else {
        n
    }
}

/// Virtual files (FileGroupDescriptorW + FileContents): browsers, archives,
/// mail clients. Written to disk so they can be dragged out again.
unsafe fn read_virtual(obj: &IDataObject, base: &Path) -> Option<Vec<Incoming>> {
    let desc = get_bytes(obj, cf("FileGroupDescriptorW"), -1)?;
    if desc.len() < 4 {
        return None;
    }
    let count = u32::from_le_bytes(desc[0..4].try_into().ok()?) as usize;
    const SIZE: usize = 592; // sizeof(FILEDESCRIPTORW)
    const NAME_AT: usize = 72;
    const ATTR_AT: usize = 32;
    let dir = new_item_dir(base);
    let mut tops: Vec<(String, bool)> = Vec::new();
    let contents = cf("FileContents");
    for i in 0..count {
        let at = 4 + i * SIZE;
        let Some(d) = desc.get(at..at + SIZE) else { break };
        let name16: Vec<u16> = d[NAME_AT..NAME_AT + 520].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let len = name16.iter().position(|&c| c == 0).unwrap_or(name16.len());
        let rel = String::from_utf16_lossy(&name16[..len]);
        let attrs = u32::from_le_bytes(d[ATTR_AT..ATTR_AT + 4].try_into().ok()?);
        let is_dir = attrs & 0x10 != 0;
        let parts: Vec<String> = rel.split(['\\', '/']).filter(|p| !p.is_empty() && *p != "..").map(safe_name).collect();
        let Some(top) = parts.first().cloned() else { continue };
        let path = parts.iter().fold(dir.clone(), |p, s| p.join(s));
        if is_dir {
            let _ = std::fs::create_dir_all(&path);
        } else {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let data = get_bytes(obj, contents, i as i32).unwrap_or_default();
            if std::fs::write(&path, data).is_err() {
                continue;
            }
        }
        let top_is_dir = parts.len() > 1 || is_dir;
        if !tops.iter().any(|(t, _)| *t == top) {
            tops.push((top, top_is_dir));
        }
    }
    if tops.is_empty() {
        let _ = std::fs::remove_dir_all(&dir);
        return None;
    }
    Some(tops.into_iter().map(|(t, _)| Incoming::Owned(dir.join(t))).collect())
}

/// Pulls everything useful out of a data object, best format first.
pub fn extract(obj: &IDataObject, tray_dir: &Path) -> Vec<Incoming> {
    unsafe {
        if let Some(paths) = read_hdrop(obj) {
            return paths.into_iter().map(|p| Incoming::Path { dir: p.is_dir(), path: p }).collect();
        }
        if let Some(v) = read_virtual(obj, tray_dir) {
            return v;
        }
        if let Some(png) = get_bytes(obj, cf("PNG"), -1).filter(|b| b.starts_with(b"\x89PNG")) {
            return vec![Incoming::Png(png)];
        }
        if let Some(png) = get_bytes(obj, CF_DIB, -1).and_then(|d| dib_to_png(&d)) {
            return vec![Incoming::Png(png)];
        }
        if let Some(b) = get_bytes(obj, CF_UNICODETEXT, -1) {
            let w: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            let len = w.iter().position(|&c| c == 0).unwrap_or(w.len());
            let s = String::from_utf16_lossy(&w[..len]);
            if !s.trim().is_empty() {
                return vec![Incoming::Text(s)];
            }
        }
    }
    Vec::new()
}

fn acceptable(obj: &IDataObject) -> bool {
    has(obj, CF_HDROP, TYMED_HGLOBAL)
        || has(obj, cf("FileGroupDescriptorW"), TYMED_HGLOBAL)
        || has(obj, cf("PNG"), TYMED(TYMED_HGLOBAL.0 | TYMED_ISTREAM.0))
        || has(obj, CF_DIB, TYMED_HGLOBAL)
        || has(obj, CF_UNICODETEXT, TYMED_HGLOBAL)
}

#[implement(IDropTarget)]
pub struct DropTarget {
    hwnd: isize,
    dir: PathBuf,
    ok: Cell<bool>,
}

impl DropTarget {
    pub fn register(hwnd: HWND, tray_dir: PathBuf) -> Result<IDropTarget> {
        let t: IDropTarget = DropTarget { hwnd: hwnd.0 as isize, dir: tray_dir, ok: Cell::new(false) }.into();
        unsafe { RegisterDragDrop(hwnd, &t)? };
        Ok(t)
    }

    fn post(&self, what: usize) {
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_APP_DRAG, WPARAM(what), LPARAM(0));
        }
    }
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(&self, obj: windows_core::Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let ok = !SELF_DRAG.with(|s| s.get()) && obj.as_ref().is_some_and(acceptable);
        self.ok.set(ok);
        unsafe { *effect = if ok { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
        if ok {
            self.post(DRAG_ENTER);
        }
        Ok(())
    }

    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        unsafe { *effect = if self.ok.get() { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        if self.ok.replace(false) {
            self.post(DRAG_LEAVE);
        }
        Ok(())
    }

    fn Drop(&self, obj: windows_core::Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, _pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let ok = self.ok.replace(false);
        let items = match (ok, obj.as_ref()) {
            (true, Some(o)) => extract(o, &self.dir),
            _ => Vec::new(),
        };
        unsafe { *effect = if items.is_empty() { DROPEFFECT_NONE } else { DROPEFFECT_COPY } };
        DROPPED.with(|d| d.borrow_mut().extend(items));
        if ok {
            self.post(DRAG_DROP);
        }
        Ok(())
    }
}

// ---- outgoing: drag-out and clipboard ---------------------------------------

unsafe fn set_global(obj: &IDataObject, cf: u16, bytes: &[u8]) -> Result<()> {
    let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1))?;
    let p = GlobalLock(h);
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), p as *mut u8, bytes.len());
    let _ = GlobalUnlock(h);
    let medium = STGMEDIUM {
        tymed: TYMED_HGLOBAL.0 as u32,
        u: STGMEDIUM_0 { hGlobal: h },
        pUnkForRelease: ManuallyDrop::new(None),
    };
    obj.SetData(&fmt(cf, TYMED_HGLOBAL, -1), &medium, true)
}

/// A shell data object for files and folders anywhere on disk. Explorer,
/// browsers, chat apps and editors all accept it. Prefers copy over move.
pub fn files_object(paths: &[PathBuf]) -> Result<IDataObject> {
    unsafe {
        let mut pidls: Vec<*const ITEMIDLIST> = Vec::new();
        for p in paths {
            if !p.exists() {
                continue;
            }
            let raw = p.to_string_lossy();
            let clean = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
            let w = crate::sys::wide(clean);
            let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            if SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut pidl, 0, None).is_ok() && !pidl.is_null() {
                pidls.push(pidl);
            }
        }
        if pidls.is_empty() {
            return Err(windows::core::Error::from(E_INVALIDARG));
        }
        let arr = SHCreateShellItemArrayFromIDLists(&pidls);
        for p in pidls {
            CoTaskMemFree(Some(p as *const _));
        }
        let obj: IDataObject = arr?.BindToHandler(None, &BHID_DataObject)?;
        let _ = set_global(&obj, cf("Preferred DropEffect"), &DROPEFFECT_COPY.0.to_le_bytes());
        Ok(obj)
    }
}

pub fn text_object(s: &str) -> Result<IDataObject> {
    unsafe {
        let obj: IDataObject = SHCreateDataObject(None, None, None::<&IDataObject>)?;
        let w = crate::sys::wide(s);
        let bytes = std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 2);
        set_global(&obj, CF_UNICODETEXT, bytes)?;
        Ok(obj)
    }
}

pub fn image_object(png: &[u8]) -> Result<IDataObject> {
    unsafe {
        let obj: IDataObject = SHCreateDataObject(None, None, None::<&IDataObject>)?;
        set_global(&obj, cf("PNG"), png)?;
        if let Some(dib) = png_to_dib(png) {
            set_global(&obj, CF_DIB, &dib)?;
        }
        Ok(obj)
    }
}

/// Starts a modal drag. Returns the effect the target chose.
pub fn drag_out(hwnd: HWND, obj: &IDataObject) -> DROPEFFECT {
    SELF_DRAG.with(|s| s.set(true));
    let r = unsafe { SHDoDragDrop(Some(hwnd), obj, None, DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK) };
    SELF_DRAG.with(|s| s.set(false));
    r.unwrap_or(DROPEFFECT_NONE)
}

/// Puts a data object on the clipboard and keeps it there after we exit.
pub fn set_clipboard(obj: &IDataObject) -> bool {
    unsafe { OleSetClipboard(obj).is_ok() && OleFlushClipboard().is_ok() }
}

pub fn read_clipboard(tray_dir: &Path) -> Vec<Incoming> {
    match unsafe { OleGetClipboard() } {
        Ok(o) => extract(&o, tray_dir),
        Err(_) => Vec::new(),
    }
}

pub fn open(path: &Path) {
    let w = crate::sys::wide(&path.to_string_lossy());
    unsafe {
        ShellExecuteW(None, windows::core::w!("open"), PCWSTR(w.as_ptr()), None, None, SW_SHOWNORMAL);
    }
}

pub fn reveal(path: &Path) {
    let args = crate::sys::wide(&format!("/select,\"{}\"", path.display()));
    unsafe {
        ShellExecuteW(None, windows::core::w!("open"), windows::core::w!("explorer.exe"), PCWSTR(args.as_ptr()), None, SW_SHOWNORMAL);
    }
}

// ---- thumbnails and image conversion ----------------------------------------

fn wic() -> Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

fn mem_stream(bytes: &[u8]) -> Option<IStream> {
    unsafe { SHCreateMemStream(Some(bytes)) }
}

/// Thumbnail (or icon) from the shell, as premultiplied BGRA.
pub fn shell_thumb(path: &Path, px: i32) -> Option<Art> {
    let w = crate::sys::wide(&path.to_string_lossy());
    unsafe {
        let f: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None).ok()?;
        let hb = f.GetImage(SIZE { cx: px, cy: px }, SIIGBF_RESIZETOFIT).ok()?;
        let art = hbitmap_pixels(hb);
        let _ = DeleteObject(hb.into());
        art
    }
}

unsafe fn hbitmap_pixels(hb: HBITMAP) -> Option<Art> {
    let mut bm = BITMAP::default();
    if GetObjectW(hb.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _)) == 0 {
        return None;
    }
    let (w, h) = (bm.bmWidth, bm.bmHeight.abs());
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut px = vec![0u8; (w * h * 4) as usize];
    let dc = GetDC(None);
    let rows = GetDIBits(dc, hb, 0, h as u32, Some(px.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
    ReleaseDC(None, dc);
    if rows == 0 {
        return None;
    }
    // Bitmaps without alpha come back with alpha = 0: make them opaque.
    if px.chunks_exact(4).all(|p| p[3] == 0) {
        px.chunks_exact_mut(4).for_each(|p| p[3] = 255);
    }
    Some(Art { w: w as u32, h: h as u32, px })
}

pub fn png_thumb(png: &[u8], px: u32) -> Option<Art> {
    media::decode_square(&mem_stream(png)?, px).ok()
}

fn encode_png(src: &IWICBitmapSource) -> Option<Vec<u8>> {
    unsafe {
        let f = wic().ok()?;
        let out = SHCreateMemStream(None)?;
        let enc = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()).ok()?;
        enc.Initialize(&out, WICBitmapEncoderNoCache).ok()?;
        let mut frame: Option<IWICBitmapFrameEncode> = None;
        let mut props: Option<IPropertyBag2> = None;
        enc.CreateNewFrame(&mut frame, &mut props).ok()?;
        let frame = frame?;
        frame.Initialize(props.as_ref()).ok()?;
        frame.WriteSource(src, std::ptr::null()).ok()?;
        frame.Commit().ok()?;
        enc.Commit().ok()?;
        Some(stream_all(&out))
    }
}

/// CF_DIB → PNG, by wrapping it as a .bmp file for WIC.
pub fn dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    if dib.len() < 40 {
        return None;
    }
    let hdr = u32::from_le_bytes(dib[0..4].try_into().ok()?) as usize;
    let bits = u16::from_le_bytes(dib[14..16].try_into().ok()?);
    let compression = u32::from_le_bytes(dib[16..20].try_into().ok()?);
    let used = u32::from_le_bytes(dib[32..36].try_into().ok()?) as usize;
    let palette = if bits <= 8 { (if used > 0 { used } else { 1 << bits }) * 4 } else { 0 };
    let masks = if compression == 3 && hdr == 40 { 12 } else { 0 };
    let offset = 14 + hdr + masks + palette;
    let mut bmp = Vec::with_capacity(14 + dib.len());
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&((14 + dib.len()) as u32).to_le_bytes());
    bmp.extend_from_slice(&[0, 0, 0, 0]);
    bmp.extend_from_slice(&(offset as u32).to_le_bytes());
    bmp.extend_from_slice(dib);
    unsafe {
        let f = wic().ok()?;
        let dec = f.CreateDecoderFromStream(&mem_stream(&bmp)?, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = dec.GetFrame(0).ok()?;
        encode_png(&frame.into())
    }
}

/// PNG → CF_DIB (32-bit, bottom-up) for apps that paste bitmaps.
pub fn png_to_dib(png: &[u8]) -> Option<Vec<u8>> {
    unsafe {
        let f = wic().ok()?;
        let dec = f.CreateDecoderFromStream(&mem_stream(png)?, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = dec.GetFrame(0).ok()?;
        let conv = f.CreateFormatConverter().ok()?;
        conv.Initialize(&frame, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
        let (mut w, mut h) = (0u32, 0u32);
        conv.GetSize(&mut w, &mut h).ok()?;
        let stride = w * 4;
        let mut px = vec![0u8; (stride * h) as usize];
        conv.CopyPixels(std::ptr::null(), stride, &mut px).ok()?;
        let mut out = Vec::with_capacity(40 + px.len());
        let header = BITMAPINFOHEADER {
            biSize: 40,
            biWidth: w as i32,
            biHeight: h as i32,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: px.len() as u32,
            ..Default::default()
        };
        out.extend_from_slice(std::slice::from_raw_parts(&header as *const _ as *const u8, 40));
        for row in px.chunks_exact(stride as usize).rev() {
            out.extend_from_slice(row);
        }
        Some(out)
    }
}

/// Writes a PNG next to nothing else in a fresh tray folder (for drag-out).
pub fn materialize_png(base: &Path, png: &[u8]) -> Option<PathBuf> {
    let p = new_item_dir(base).join("Image.png");
    std::fs::write(&p, png).ok()?;
    Some(p)
}

pub fn tray_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("Islet").join("tray")
}

/// Removes leftovers from a previous run (tray contents aren't persisted).
pub fn clean_tray_dir() {
    let _ = std::fs::remove_dir_all(tray_dir());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_made_safe() {
        assert_eq!(safe_name("a:b?.txt"), "a_b_.txt");
        assert_eq!(safe_name("  ..  "), "item");
        assert_eq!(safe_name("ok.png"), "ok.png");
    }

    #[test]
    fn files_object_exposes_hdrop_and_copy_preference() {
        unsafe {
            let _ = OleInitialize(None);
        }
        let dir = std::env::temp_dir().join(format!("islet-dnd-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("sample.txt");
        std::fs::write(&file, b"hello islet").unwrap();

        let obj = files_object(std::slice::from_ref(&file)).expect("files_object failed");
        assert!(has(&obj, CF_HDROP, TYMED_HGLOBAL), "CF_HDROP missing from shell IDataObject");
        let extracted = unsafe { read_hdrop(&obj) }.expect("read_hdrop failed");
        assert_eq!(extracted.len(), 1);
        assert_eq!(extracted[0].file_name(), file.file_name());

        let bytes = unsafe { get_bytes(&obj, cf("Preferred DropEffect"), -1) }
            .expect("Preferred DropEffect should be stored on shell IDataObject");
        assert!(bytes.len() >= 4);
        let eff = u32::from_le_bytes(bytes[..4].try_into().unwrap());
        assert_eq!(eff, DROPEFFECT_COPY.0, "expected Preferred DropEffect = COPY");

        // Non-existent path must cleanly return Err rather than panic.
        assert!(files_object(&[dir.join("missing-does-not-exist.txt")]).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

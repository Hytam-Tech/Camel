//! The real Windows shell icon for a file (its .exe/.lnk/.url/.ico art), as RGBA for a Spotlight row.
//! Local only: it asks the shell for the file's icon and copies the pixels out.

use std::ffi::c_void;
use std::path::Path;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, HGDIOBJ, ReleaseDC,
};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
use windows::core::{HSTRING, PCWSTR};

/// `(width, height, rgba)` of the file's icon, or `None` when the shell has no icon for it.
pub fn icon_rgba(path: &Path) -> Option<([usize; 2], Vec<u8>)> {
    unsafe {
        let wide = HSTRING::from(path.as_os_str());
        let mut info = SHFILEINFOW::default();
        let r =
            SHGetFileInfoW(PCWSTR(wide.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(0), Some(&mut info), size_of::<SHFILEINFOW>() as u32, SHGFI_ICON | SHGFI_LARGEICON);
        if r == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let out = hicon_rgba(info.hIcon);
        let _ = DestroyIcon(info.hIcon);
        out
    }
}

/// An icon that belongs to another program, such as a tray icon. The handle is not trusted and stays the owner's: a bad
/// one is `None`.
pub fn shared_icon_rgba(icon: HICON) -> Option<([usize; 2], Vec<u8>)> {
    // SAFETY: Windows checks the handle and fails on a bad one; the bitmaps read from it are copies made for this call.
    unsafe { hicon_rgba(icon) }
}

/// The shell's picture of `name` (a file path, or `shell:AppsFolder\<app id>` for a packaged app) at `px` pixels,
/// as straight RGBA. Larger than `icon_rgba`'s 32 px, so the dock stays sharp at high DPI, and it is the only way to
/// get a Store app's own icon rather than ApplicationFrameHost's.
pub fn image_rgba(name: &str, px: i32) -> Option<([usize; 2], Vec<u8>)> {
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::HBITMAP;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY};
    unsafe {
        // the worker thread is new; a second call on a thread that has COM is harmless
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(name), None).ok()?;
        let bitmap: HBITMAP = factory.GetImage(SIZE { cx: px, cy: px }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK).ok()?;
        let mut bm = BITMAP::default();
        GetObjectW(HGDIOBJ(bitmap.0), size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void));
        let (w, h) = (bm.bmWidth.max(0) as usize, bm.bmHeight.max(0) as usize);
        let dc = GetDC(None);
        let mut px = read_32bpp(dc, bitmap, w, h);
        ReleaseDC(None, dc);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        for p in px.as_chunks_mut::<4>().0.iter_mut() {
            p.swap(0, 2); // BGRA to RGBA
            unpremultiply(p);
        }
        (w > 0 && h > 0 && px.as_chunks::<4>().0.iter().any(|p| p[3] != 0)).then_some(([w, h], px))
    }
}

/// The shell hands out premultiplied pixels; the renderer takes straight ones, or soft edges come out dark.
fn unpremultiply(p: &mut [u8; 4]) {
    let a = u32::from(p[3]);
    if a != 0 && a != 255 {
        for c in &mut p[..3] {
            *c = (u32::from(*c) * 255 / a).min(255) as u8;
        }
    }
}

/// Copies an HICON's colour bitmap into RGBA. When the icon carries no alpha channel (older, mask-based icons),
/// its 1-bpp AND mask decides which pixels are transparent.
unsafe fn hicon_rgba(hicon: HICON) -> Option<([usize; 2], Vec<u8>)> {
    unsafe {
        let mut ii = ICONINFO::default();
        GetIconInfo(hicon, &mut ii).ok()?;
        let mut bm = BITMAP::default();
        GetObjectW(HGDIOBJ(ii.hbmColor.0), size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void));
        let (w, h) = (bm.bmWidth.max(0) as usize, bm.bmHeight.max(0) as usize);
        // no icon is larger than this; a bitmap that says so would only ask for a huge buffer
        let (w, h) = if w.max(h) > 1024 { (0, 0) } else { (w, h) };
        let dc = GetDC(None);
        let mut color = read_32bpp(dc, ii.hbmColor, w, h);
        let has_alpha = color.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
        if !has_alpha {
            let mask = read_32bpp(dc, ii.hbmMask, w, h);
            for (px, m) in color.as_chunks_mut::<4>().0.iter_mut().zip(mask.as_chunks::<4>().0.iter()) {
                px[3] = if m[0] != 0 { 0 } else { 255 }; // AND-mask bit set = transparent
            }
        }
        ReleaseDC(None, dc);
        let _ = DeleteObject(HGDIOBJ(ii.hbmColor.0));
        let _ = DeleteObject(HGDIOBJ(ii.hbmMask.0));
        for px in color.as_chunks_mut::<4>().0.iter_mut() {
            px.swap(0, 2); // GetDIBits gives BGRA; egui wants RGBA
        }
        (w > 0 && h > 0).then_some(([w, h], color))
    }
}

/// Reads a GDI bitmap into a top-down 32-bpp BGRA buffer, zero-filled on failure.
unsafe fn read_32bpp(dc: windows::Win32::Graphics::Gdi::HDC, hbm: windows::Win32::Graphics::Gdi::HBITMAP, w: usize, h: usize) -> Vec<u8> {
    unsafe {
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // negative = top-down, so row 0 is the top
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; w * h * 4];
        GetDIBits(dc, hbm, 0, h as u32, Some(buf.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS);
        buf
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn premultiplied_pixels_are_made_straight() {
        let mut p = [64, 32, 0, 128];
        super::unpremultiply(&mut p);
        assert_eq!(p, [127, 63, 0, 128]);
        let mut clear = [0, 0, 0, 0];
        super::unpremultiply(&mut clear);
        assert_eq!(clear, [0, 0, 0, 0]);
    }
}

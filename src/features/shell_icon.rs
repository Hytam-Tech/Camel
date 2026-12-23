//! What the Windows shell knows about programs: icons as RGBA, names, and the list of Start apps.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, HGDIOBJ, ReleaseDC,
};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
use windows::core::{HSTRING, PCWSTR};

/// `(width, height, rgba)`; `None` when the shell has no icon for it.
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

/// For another program's icon: the handle is not trusted and stays the owner's.
pub fn shared_icon_rgba(icon: HICON) -> Option<([usize; 2], Vec<u8>)> {
    // SAFETY: Windows fails on a bad handle, and the bitmaps read from it are copies.
    unsafe { hicon_rgba(icon) }
}

/// `name` is a file path or `shell:AppsFolder\<app id>`; the only way to get a Store app's own icon.
pub fn image_rgba(name: &str, px: i32) -> Option<([usize; 2], Vec<u8>)> {
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::HBITMAP;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY};
    unsafe {
        // harmless on a thread that has COM already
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

/// Copies a string the shell allocated, and frees it.
///
/// # Safety
/// The pointer must come from a shell call that hands it over.
unsafe fn take_text(raw: windows::core::Result<windows::core::PWSTR>) -> Option<String> {
    let raw = raw.ok()?;
    // SAFETY: the caller's promise; freed once, after the copy.
    unsafe {
        let text = raw.to_string();
        windows::Win32::System::Com::CoTaskMemFree(Some(raw.0.cast()));
        text.ok()
    }
}

pub struct StartApp {
    pub name: String,
    /// What follows `shell:AppsFolder\`.
    pub id: String,
    /// The program behind it and its arguments; none for a Store app.
    pub exe: Option<PathBuf>,
    pub args: String,
}

/// Everything Windows lists under All apps, Store apps included. Slow (hundreds of ms): not for the UI thread.
pub fn start_apps() -> Vec<StartApp> {
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, IEnumShellItems, IShellItem, IShellItem2, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
    };
    use windows::core::{GUID, Interface, w};
    // System.Link.TargetParsingPath and System.Link.Arguments
    const TARGET: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xb9b4b3fc_2b51_4a42_b5d8_324146afcf25), pid: 2 };
    const ARGUMENTS: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x436f2667_14e2_4feb_b30a_146c53b5b674), pid: 100 };
    let mut out = Vec::new();
    // SAFETY: COM calls on interfaces that live here; the strings go through `take_text`.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let items = SHCreateItemFromParsingName::<_, _, IShellItem>(w!("shell:AppsFolder"), None)
            .and_then(|folder| folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems));
        let Ok(items) = items else { return out };
        let mut next = [None];
        while items.Next(&mut next, None).is_ok()
            && let Some(item) = next[0].take()
        {
            let (Some(name), Some(id)) = (take_text(item.GetDisplayName(SIGDN_NORMALDISPLAY)), take_text(item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING)))
            else {
                continue;
            };
            let link = item.cast::<IShellItem2>().ok();
            let read = |key: &PROPERTYKEY| link.as_ref().and_then(|l| take_text(l.GetString(key)));
            out.push(StartApp { name, id, exe: read(&TARGET).map(PathBuf::from), args: read(&ARGUMENTS).unwrap_or_default() });
        }
    }
    out
}

/// "Visual Studio Code" rather than "Code". `name` is as for `image_rgba`.
pub fn display_name(name: &str) -> Option<String> {
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY};
    // System.FileDescription
    const DESCRIPTION: PROPERTYKEY = PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0x0cef7d53_fa64_11d1_a203_0000f81fedee), pid: 3 };
    let text = unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let item: IShellItem2 = SHCreateItemFromParsingName(&HSTRING::from(name), None).ok()?;
        take_text(if name.starts_with("shell:") { item.GetDisplayName(SIGDN_NORMALDISPLAY) } else { item.GetString(&DESCRIPTION) })?
    };
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(text)
}

/// The shell's pixels are premultiplied; the renderer takes straight ones, or soft edges come out dark.
fn unpremultiply(p: &mut [u8; 4]) {
    let a = u32::from(p[3]);
    if a != 0 && a != 255 {
        for c in &mut p[..3] {
            *c = (u32::from(*c) * 255 / a).min(255) as u8;
        }
    }
}

/// Older icons have no alpha channel: their 1-bpp AND mask says which pixels are transparent.
unsafe fn hicon_rgba(hicon: HICON) -> Option<([usize; 2], Vec<u8>)> {
    unsafe {
        let mut ii = ICONINFO::default();
        GetIconInfo(hicon, &mut ii).ok()?;
        let mut bm = BITMAP::default();
        GetObjectW(HGDIOBJ(ii.hbmColor.0), size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void));
        let (w, h) = (bm.bmWidth.max(0) as usize, bm.bmHeight.max(0) as usize);
        // a bitmap that claims more would only ask for a huge buffer
        let (w, h) = if w.max(h) > 256 { (0, 0) } else { (w, h) };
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
            px.swap(0, 2); // BGRA to RGBA
        }
        (w > 0 && h > 0).then_some(([w, h], color))
    }
}

/// Top-down 32-bpp BGRA, zero-filled on failure.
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
    fn an_icon_larger_than_any_real_one_is_refused() {
        use super::*;
        use windows::Win32::Graphics::Gdi::CreateBitmap;
        use windows::Win32::UI::WindowsAndMessaging::CreateIconIndirect;
        let size_of_icon = |side: i32| {
            // SAFETY: the bitmaps and the icon are made here and freed once.
            unsafe {
                let (color, mask) = (CreateBitmap(side, side, 1, 32, None), CreateBitmap(side, side, 1, 1, None));
                let icon = CreateIconIndirect(&ICONINFO { fIcon: true.into(), hbmColor: color, hbmMask: mask, ..Default::default() }).unwrap();
                let read = shared_icon_rgba(icon);
                let _ = (DestroyIcon(icon), DeleteObject(color.into()), DeleteObject(mask.into()));
                read.map(|(size, _)| size)
            }
        };
        assert_eq!((size_of_icon(256), size_of_icon(257)), (Some([256, 256]), None));
    }

    #[test]
    fn a_program_is_called_what_it_calls_itself() {
        let cmd = std::env::var("SystemRoot").unwrap() + r"\System32\cmd.exe";
        assert!(super::display_name(&cmd).is_some_and(|n| n.contains(' ')), "the description, not the file name");
        assert_eq!(super::display_name(r"C:\no\such.exe"), None);
    }

    #[test]
    fn windows_lists_its_start_apps_by_name_and_id() {
        let apps = super::start_apps();
        // Windows Server and CI images have no Store apps, but all have these
        assert!(!apps.is_empty() && apps.iter().all(|a| !a.id.is_empty()));
        assert!(apps.iter().any(|a| a.exe.as_ref().is_some_and(|e| e.is_file())), "programs know their file");
    }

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

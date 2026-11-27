//! Porta: список программ, запуск, иконки.

use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Serialize, Clone)]
pub struct AppEntry {
    pub name: String,
    pub path: String,
    pub group: String,
}

const SKIP: &[&str] = &[
    "uninstall", "удал", "деинстал", "readme", "help", "справк", "website", "веб-сайт", "documentation",
    "документац", "license", "лиценз", "release notes", "what's new",
];

fn walk(dir: &Path, root: &Path, out: &mut Vec<AppEntry>, depth: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth < 4 {
                walk(&p, root, out, depth + 1);
            }
            continue;
        }
        let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("").to_lowercase();
        if !matches!(ext.as_str(), "lnk" | "url" | "desktop" | "appref-ms") {
            continue;
        }
        let mut name = p.file_stem().and_then(|x| x.to_str()).unwrap_or("").to_string();
        if ext == "desktop" {
            let Ok(t) = std::fs::read_to_string(&p) else { continue };
            if t.lines().any(|l| l.trim() == "NoDisplay=true") {
                continue;
            }
            if let Some(n) = t.lines().find_map(|l| l.strip_prefix("Name=")) {
                name = n.to_string();
            }
        }
        let low = name.to_lowercase();
        if name.is_empty() || SKIP.iter().any(|s| low.contains(s)) {
            continue;
        }
        let group = p
            .parent()
            .and_then(|d| d.strip_prefix(root).ok())
            .map(|r| r.to_string_lossy().to_string())
            .unwrap_or_default();
        out.push(AppEntry { name, path: p.to_string_lossy().to_string(), group });
    }
}

pub fn list() -> Vec<AppEntry> {
    let mut roots: Vec<PathBuf> = vec![];
    #[cfg(windows)]
    {
        for v in ["APPDATA", "ProgramData"] {
            if let Ok(b) = std::env::var(v) {
                roots.push(Path::new(&b).join("Microsoft\\Windows\\Start Menu\\Programs"));
            }
        }
        if let Ok(h) = std::env::var("USERPROFILE") {
            roots.push(Path::new(&h).join("Desktop"));
        }
        if let Ok(h) = std::env::var("PUBLIC") {
            roots.push(Path::new(&h).join("Desktop"));
        }
    }
    #[cfg(not(windows))]
    {
        roots.push(PathBuf::from("/usr/share/applications"));
        if let Ok(h) = std::env::var("HOME") {
            roots.push(Path::new(&h).join(".local/share/applications"));
        }
    }
    let mut out = vec![];
    for r in &roots {
        walk(r, r, &mut out, 0);
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name));
    out
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// verb: "open" | "runas" | "folder"
pub fn launch(path: &str, verb: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use win62::core::PCWSTR;
        use win62::Win32::UI::Shell::ShellExecuteW;
        use win62::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let (file, params, v) = if verb == "folder" {
            ("explorer.exe".to_string(), format!("/select,\"{path}\""), "open")
        } else {
            (path.to_string(), String::new(), if verb == "runas" { "runas" } else { "open" })
        };
        let (f, p, vv) = (wide(&file), wide(&params), wide(v));
        let r = unsafe {
            ShellExecuteW(None, PCWSTR(vv.as_ptr()), PCWSTR(f.as_ptr()), PCWSTR(p.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL)
        };
        if r.0 as isize <= 32 {
            return Err(format!("ShellExecute: {}", r.0 as isize));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let p = Path::new(path);
        let res = if verb == "folder" {
            std::process::Command::new("xdg-open").arg(p.parent().unwrap_or(p)).spawn()
        } else if path.ends_with(".desktop") {
            std::process::Command::new("gtk-launch")
                .arg(p.file_name().and_then(|x| x.to_str()).unwrap_or(""))
                .spawn()
        } else {
            std::process::Command::new("xdg-open").arg(p).spawn()
        };
        res.map(|_| ()).map_err(|e| e.to_string())
    }
}

/// Иконка программы 96×96 RGBA в base64 (только Windows).
#[cfg(windows)]
pub fn icon(path: &str) -> Option<String> {
    use base64::Engine;
    use win62::core::PCWSTR;
    use win62::Win32::Graphics::Gdi::*;
    use win62::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
    use win62::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    use win62::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
    use win62::Win32::UI::Shell::*;
    use win62::Win32::UI::WindowsAndMessaging::{DestroyIcon, DrawIconEx, DI_NORMAL};

    const S: i32 = 96;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let wp = wide(path);
        let mut sfi = SHFILEINFOW::default();
        let r = SHGetFileInfoW(
            PCWSTR(wp.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX,
        );
        if r == 0 {
            return None;
        }
        let render = |list: i32| -> Option<Vec<u8>> {
            let il: IImageList = SHGetImageList(list).ok()?;
            let hicon = il.GetIcon(sfi.iIcon, ILD_TRANSPARENT.0).ok()?;
            let hdc = CreateCompatibleDC(None);
            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: S,
                biHeight: -S,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let hbm = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let old = SelectObject(hdc, hbm.into());
            let _ = DrawIconEx(hdc, 0, 0, hicon, S, S, 0, None, DI_NORMAL);
            let raw = std::slice::from_raw_parts(bits as *const u8, (S * S * 4) as usize);
            let mut out = raw.to_vec();
            for px in out.chunks_mut(4) {
                px.swap(0, 2);
            }
            SelectObject(hdc, old);
            let _ = DeleteObject(hbm.into());
            let _ = DeleteDC(hdc);
            let _ = DestroyIcon(hicon);
            Some(out)
        };
        // Крупная иконка; если программа отдала маленькую (лежит в углу) — берём 48 px и растягиваем.
        let mut px = render(SHIL_JUMBO as i32)?;
        let edge = (0..S as usize).any(|y| (48..S as usize).any(|x| px[(y * S as usize + x) * 4 + 3] > 0));
        if !edge {
            if let Some(p2) = render(SHIL_EXTRALARGE as i32) {
                px = p2;
            }
        }
        Some(base64::engine::general_purpose::STANDARD.encode(&px))
    }
}

#[cfg(not(windows))]
pub fn icon(_path: &str) -> Option<String> {
    None
}

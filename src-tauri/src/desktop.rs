//! Windows: «живые обои». Окно VITRUM встраивается в слой рабочего стола
//! (WorkerW) — под значками, но над картинкой обоев. Плюс чтение текущих обоев
//! и определение полноэкранных приложений (для автоскрытия).

use base64::Engine;
use win62::core::{w, BOOL, PCWSTR};
use win62::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use win62::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use win62::Win32::UI::WindowsAndMessaging::*;

unsafe extern "system" fn enum_cb(top: HWND, lp: LPARAM) -> BOOL {
    if let Ok(dv) = FindWindowExW(Some(top), None, w!("SHELLDLL_DefView"), PCWSTR::null()) {
        if !dv.is_invalid() {
            if let Ok(wk) = FindWindowExW(None, Some(top), w!("WorkerW"), PCWSTR::null()) {
                *(lp.0 as *mut HWND) = wk;
            }
        }
    }
    BOOL(1)
}

/// Окно-хозяин для «живых обоев».
fn wallpaper_host() -> Option<HWND> {
    unsafe {
        let progman = FindWindowW(w!("Progman"), PCWSTR::null()).ok()?;
        // Просим Explorer создать слой WorkerW между обоями и значками.
        let mut r = 0usize;
        let _ = SendMessageTimeoutW(progman, 0x052C, WPARAM(0xD), LPARAM(0x1), SMTO_NORMAL, 1000, Some(&mut r));
        let _ = SendMessageTimeoutW(progman, 0x052C, WPARAM(0), LPARAM(0), SMTO_NORMAL, 1000, Some(&mut r));
        // Windows 11 24H2+: WorkerW — дочернее окно Progman.
        if let Ok(wk) = FindWindowExW(Some(progman), None, w!("WorkerW"), PCWSTR::null()) {
            if !wk.is_invalid() {
                return Some(wk);
            }
        }
        // Старые сборки: WorkerW — соседнее окно после того, где лежит SHELLDLL_DefView.
        let mut found = HWND::default();
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut found as *mut HWND as isize));
        if !found.is_invalid() {
            return Some(found);
        }
        None
    }
}

/// Встраивает окно под значки рабочего стола. x,y,w,h — экранные физические пиксели.
pub fn attach(hwnd: HWND, x: i32, y: i32, w: i32, h: i32) -> bool {
    let Some(host) = wallpaper_host() else { return false };
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(
            hwnd,
            GWL_EXSTYLE,
            ex | (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0) as isize,
        );
        if SetParent(hwnd, Some(host)).is_err() {
            return false;
        }
        HOST.store(host.0 as isize, std::sync::atomic::Ordering::SeqCst);
        let mut pt = POINT { x, y };
        let _ = ScreenToClient(host, &mut pt);
        let _ = SetWindowPos(hwnd, Some(HWND_TOP), pt.x, pt.y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
    true
}

static HOST: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Окно всё ещё встроено (Explorer мог перезапуститься).
/// GetParent у окна-popup возвращает владельца, а не родителя, поэтому сверяем через GetAncestor.
pub fn attached(hwnd: HWND) -> bool {
    unsafe {
        let host = HOST.load(std::sync::atomic::Ordering::SeqCst);
        if host == 0 || !IsWindow(Some(HWND(host as _))).as_bool() {
            return false;
        }
        GetAncestor(hwnd, GA_PARENT).0 as isize == host
    }
}

pub fn detach(hwnd: HWND) {
    unsafe {
        let _ = SetParent(hwnd, None);
    }
}

fn wallpaper_path() -> Option<String> {
    let mut buf = [0u16; 1024];
    unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr() as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok()?;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
    let s = String::from_utf16_lossy(&buf[..n]);
    if s.is_empty() { None } else { Some(s) }
}

/// Перерисовать обои (после выхода, чтобы не осталось последнего кадра).
pub fn refresh_wallpaper() {
    if let Some(p) = wallpaper_path() {
        let mut v: Vec<u16> = p.encode_utf16().collect();
        v.push(0);
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_SETDESKWALLPAPER,
                0,
                Some(v.as_mut_ptr() as *mut _),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
    }
}

fn mime(b: &[u8]) -> &'static str {
    if b.starts_with(&[0x89, b'P', b'N', b'G']) {
        "image/png"
    } else if b.starts_with(b"BM") {
        "image/bmp"
    } else if b.len() > 12 && &b[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "image/jpeg"
    }
}

/// Текущие обои как data URL (или None — тогда сплошной цвет).
pub fn wallpaper_data_url() -> Option<String> {
    let mut cands = vec![];
    if let Some(p) = wallpaper_path() {
        cands.push(std::path::PathBuf::from(p));
    }
    if let Ok(a) = std::env::var("APPDATA") {
        cands.push(std::path::Path::new(&a).join("Microsoft\\Windows\\Themes\\TranscodedWallpaper"));
    }
    for c in cands {
        if let Ok(b) = std::fs::read(&c) {
            if b.len() > 64 {
                return Some(format!("data:{};base64,{}", mime(&b), base64::engine::general_purpose::STANDARD.encode(&b)));
            }
        }
    }
    None
}

pub fn desktop_color() -> String {
    let c = unsafe { win62::Win32::Graphics::Gdi::GetSysColor(win62::Win32::Graphics::Gdi::COLOR_BACKGROUND) };
    format!("#{:02x}{:02x}{:02x}", c & 0xff, (c >> 8) & 0xff, (c >> 16) & 0xff)
}

/// Активное окно занимает весь монитор `mon` (x,y,w,h) — игра или видео на весь экран.
pub fn fullscreen_on(own: &[isize], mon: (i32, i32, i32, i32)) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() || own.contains(&(fg.0 as isize)) {
            return false;
        }
        let mut cls = [0u16; 64];
        let n = GetClassNameW(fg, &mut cls) as usize;
        let cls = String::from_utf16_lossy(&cls[..n]);
        if matches!(cls.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            return false;
        }
        let mut r = RECT::default();
        if GetWindowRect(fg, &mut r).is_err() {
            return false;
        }
        let hm = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(hm, &mut mi).as_bool() {
            return false;
        }
        let m = mi.rcMonitor;
        let same = m.left == mon.0 && m.top == mon.1 && (m.right - m.left) == mon.2;
        same && r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

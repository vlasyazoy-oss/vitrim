//! Уведомления для острова: громкость и «мигающие» окна (новые сообщения в Telegram, Discord и т.д.).

use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use win62::core::PCWSTR;
use win62::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WPARAM};
use win62::Win32::System::LibraryLoader::GetModuleHandleW;
use win62::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use win62::Win32::UI::WindowsAndMessaging::*;

#[derive(Serialize, Clone)]
struct Note {
    app: String,
    title: String,
}

static APP: OnceLock<AppHandle> = OnceLock::new();
static SHELL_MSG: AtomicU32 = AtomicU32::new(0);
static LAST: OnceLock<Mutex<HashMap<isize, Instant>>> = OnceLock::new();

const HSHELL_FLASH: usize = 0x8006;

pub fn start(app: AppHandle) {
    let _ = APP.set(app.clone());
    std::thread::spawn(shell_thread);
    std::thread::spawn(move || volume_thread(app));
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn exe_name(hwnd: HWND) -> String {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buf = [0u16; 520];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, win62::core::PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return String::new();
        }
        let p = String::from_utf16_lossy(&buf[..n as usize]);
        p.rsplit('\\').next().unwrap_or(&p).trim_end_matches(".exe").trim_end_matches(".EXE").to_string()
    }
}

fn title(hwnd: HWND) -> String {
    unsafe {
        let mut buf = [0u16; 512];
        let n = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}

fn pretty(exe: &str) -> String {
    let l = exe.to_lowercase();
    for (k, n) in [("telegram", "Telegram"), ("discord", "Discord"), ("steam", "Steam"), ("whatsapp", "WhatsApp"), ("slack", "Slack"), ("teams", "Teams"), ("skype", "Skype"), ("viber", "Viber"), ("zoom", "Zoom")] {
        if l.contains(k) {
            return n.into();
        }
    }
    let mut c = exe.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => "Окно".into(),
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let sm = SHELL_MSG.load(Ordering::SeqCst);
    if sm != 0 && msg == sm && wp.0 == HSHELL_FLASH {
        let w = HWND(lp.0 as _);
        let key = lp.0;
        let map = LAST.get_or_init(|| Mutex::new(HashMap::new()));
        let fresh = {
            let mut m = map.lock().unwrap();
            let now = Instant::now();
            let fresh = m.get(&key).map(|t| now.duration_since(*t) > Duration::from_secs(8)).unwrap_or(true);
            if fresh {
                m.insert(key, now);
            }
            fresh
        };
        if fresh {
            let exe = exe_name(w);
            if !exe.to_lowercase().contains("vitrum") {
                if let Some(app) = APP.get() {
                    let _ = app.emit("notify", Note { app: pretty(&exe), title: title(w) });
                }
            }
        }
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

fn shell_thread() {
    unsafe {
        let Ok(hi) = GetModuleHandleW(None) else { return };
        let cls = wide("VitrumShellHook");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hi.into(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            PCWSTR(cls.as_ptr()),
            PCWSTR(cls.as_ptr()),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hi.into()),
            None,
        ) else {
            return;
        };
        let name = wide("SHELLHOOK");
        SHELL_MSG.store(RegisterWindowMessageW(PCWSTR(name.as_ptr())), Ordering::SeqCst);
        let _ = RegisterShellHookWindow(hwnd);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[derive(Serialize, Clone)]
struct Vol {
    level: f32,
    muted: bool,
}

fn volume_thread(app: AppHandle) {
    use win62::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use win62::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
    use win62::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return };
        let mut ep: Option<IAudioEndpointVolume> = None;
        let mut last: Option<(i32, bool)> = None;
        let mut tick = 0u32;
        loop {
            if ep.is_none() || tick % 25 == 0 {
                ep = en
                    .GetDefaultAudioEndpoint(eRender, eConsole)
                    .and_then(|d| d.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None))
                    .ok();
            }
            tick = tick.wrapping_add(1);
            if let Some(v) = &ep {
                if let (Ok(l), Ok(m)) = (v.GetMasterVolumeLevelScalar(), v.GetMute()) {
                    let cur = ((l * 100.0).round() as i32, m.as_bool());
                    if let Some(p) = last {
                        if p != cur {
                            let _ = app.emit("volume", Vol { level: l, muted: cur.1 });
                        }
                    }
                    last = Some(cur);
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
#[cfg(windows)]
mod desktop;
mod icons;
mod launcher;
mod steam;
#[cfg(windows)]
mod media;
#[cfg(windows)]
mod notify;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindowBuilder};

/// Интерактивные прямоугольники (CSS-пиксели относительно окна): остров, панели, виджеты.
/// Вне них окно «прозрачно» для мыши — клики уходят в программы под ним.
#[derive(Default)]
struct Hit(Mutex<Vec<[f64; 4]>>);

/// Текущий монитор: номер и прямоугольник (физические пиксели).
#[derive(Default)]
struct Mon(Mutex<(usize, (i32, i32, i32, i32))>);

/// Окно «живых обоев» встроено под значки.
struct Wall(AtomicBool);
/// Автоскрытие в полноэкранных приложениях.
struct AutoHide(AtomicBool);
/// Мы сами спрятали остров из-за полноэкранного окна.
struct HiddenByFs(AtomicBool);
struct Sys(Mutex<sysinfo::System>);
struct Net(Mutex<(sysinfo::Networks, std::time::Instant)>);

#[tauri::command]
fn set_hit_regions(state: tauri::State<'_, Hit>, regions: Vec<[f64; 4]>) {
    if std::env::var("VITRUM_DEBUG").is_ok() {
        eprintln!("[hit] {:?}", regions);
    }
    *state.0.lock().unwrap() = regions;
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    shutdown(&app);
    app.exit(0);
}

#[tauri::command]
fn media_cmd(cmd: String) {
    #[cfg(windows)]
    media::command(&cmd);
    #[cfg(not(windows))]
    let _ = cmd;
}

#[tauri::command]
fn media_seek(sec: f64) {
    #[cfg(windows)]
    media::seek(sec);
    #[cfg(not(windows))]
    let _ = sec;
}

#[tauri::command]
fn media_select(id: String) {
    #[cfg(windows)]
    media::select(id);
    #[cfg(not(windows))]
    let _ = id;
}

#[tauri::command]
fn media_no_web(key: String) {
    #[cfg(windows)]
    media::no_web_art(key);
    #[cfg(not(windows))]
    let _ = key;
}

/// Поиск файлов по имени в папках пользователя (для Porta).
#[tauri::command]
async fn search_files(q: String) -> Vec<(String, String)> {
    let q = q.trim().to_lowercase();
    if q.chars().count() < 2 {
        return vec![];
    }
    let mut roots = vec![];
    if let Ok(h) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        for d in ["Desktop", "Documents", "Downloads", "Music", "Videos", "Pictures", "OneDrive\\Desktop", "OneDrive\\Documents", "Рабочий стол"] {
            roots.push(std::path::Path::new(&h).join(d));
        }
    }
    let mut out = vec![];
    let mut stack: Vec<(std::path::PathBuf, u32)> = roots.into_iter().filter(|p| p.is_dir()).map(|p| (p, 0)).collect();
    let mut seen = 0u32;
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > 60_000 || out.len() >= 40 {
                return out;
            }
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || name.eq_ignore_ascii_case("node_modules") || name.eq_ignore_ascii_case("desktop.ini") {
                continue;
            }
            let path = e.path();
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if name.to_lowercase().contains(&q) {
                out.push((name.clone(), path.to_string_lossy().to_string()));
            }
            if is_dir && depth < 4 {
                stack.push((path, depth + 1));
            }
        }
    }
    out
}

#[tauri::command]
fn platform() -> &'static str {
    if cfg!(windows) { "windows" } else { "linux" }
}

/// Включить/выключить слой «за значками». Возвращает фактическое состояние.
#[tauri::command]
async fn set_layer(app: AppHandle, desktop: bool) -> bool {
    if desktop {
        ensure_wall(&app)
    } else {
        drop_wall(&app);
        false
    }
}

#[tauri::command]
fn wall_active(app: AppHandle) -> bool {
    app.state::<Wall>().0.load(Ordering::SeqCst)
}

#[derive(serde::Serialize)]
struct Wallpaper {
    img: Option<String>,
    color: String,
}

#[tauri::command]
async fn get_wallpaper() -> Wallpaper {
    #[cfg(windows)]
    {
        Wallpaper { img: desktop::wallpaper_data_url(), color: desktop::desktop_color() }
    }
    #[cfg(not(windows))]
    {
        Wallpaper { img: None, color: "#0b1018".into() }
    }
}

#[tauri::command]
fn set_autohide(app: AppHandle, on: bool) {
    app.state::<AutoHide>().0.store(on, Ordering::SeqCst);
}

#[tauri::command]
fn next_monitor(app: AppHandle) {
    move_to_next_monitor(&app);
}

#[tauri::command]
fn focus_main(app: AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_ignore_cursor_events(false);
        let _ = w.set_focus();
    }
}

#[tauri::command]
async fn list_apps() -> Vec<launcher::AppEntry> {
    launcher::list()
}

#[tauri::command]
async fn app_icon(path: String) -> Option<String> {
    launcher::icon(&path)
}

#[tauri::command]
fn launch_app(path: String, verb: Option<String>) -> Result<(), String> {
    launcher::launch(&path, verb.as_deref().unwrap_or("open"))
}

#[tauri::command]
async fn icons_info() -> icons::Info {
    icons::info()
}

#[tauri::command]
async fn icons_preview(cfgs: Vec<icons::filter::Cfg>, n: usize) -> Vec<icons::Shown> {
    icons::preview(&cfgs, n)
}

#[tauri::command]
async fn icons_apply(cfg: icons::filter::Cfg) -> Result<icons::Info, String> {
    icons::apply(cfg)
}

#[tauri::command]
async fn icons_public() -> Result<icons::Info, String> {
    icons::apply_public()
}

#[tauri::command]
async fn icons_restore() -> Result<icons::Info, String> {
    icons::restore()
}

#[tauri::command]
async fn steam_games() -> Vec<steam::Game> {
    steam::games()
}

#[tauri::command]
async fn steam_art(appid: String) -> Option<String> {
    steam::art(&appid)
}

#[derive(serde::Serialize)]
struct Stats {
    cpu: f32,
    mem_used: u64,
    mem_total: u64,
    /// Сеть, байт в секунду.
    net_rx: f64,
    net_tx: f64,
}

#[tauri::command]
fn system_stats(state: tauri::State<'_, Sys>, net: tauri::State<'_, Net>) -> Stats {
    let mut s = state.0.lock().unwrap();
    s.refresh_cpu_usage();
    s.refresh_memory();
    let mut n = net.0.lock().unwrap();
    let dt = n.1.elapsed().as_secs_f64().max(0.2);
    n.0.refresh();
    n.1 = std::time::Instant::now();
    let (mut rx, mut tx) = (0u64, 0u64);
    for (_, d) in n.0.iter() {
        rx += d.received();
        tx += d.transmitted();
    }
    Stats {
        cpu: s.global_cpu_usage(),
        mem_used: s.used_memory(),
        mem_total: s.total_memory(),
        net_rx: rx as f64 / dt,
        net_tx: tx as f64 / dt,
    }
}

// ---------------------------------------------------------------- мониторы

/// Номер монитора из аргумента `--monitor N` (N с 1).
fn monitor_from_args() -> Option<usize> {
    let a: Vec<String> = std::env::args().collect();
    a.iter()
        .position(|x| x == "--monitor")
        .and_then(|i| a.get(i + 1))
        .and_then(|v| v.parse::<usize>().ok())
        .map(|n| n.saturating_sub(1))
}

fn monitor_file(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_config_dir().ok().map(|d| d.join("monitor.txt"))
}

/// Файл хранит «номер|имя|x|y». Ищем монитор по имени и положению — номера в Windows могут меняться.
fn load_monitor(app: &AppHandle) -> Option<usize> {
    let txt = std::fs::read_to_string(monitor_file(app)?).ok()?;
    let parts: Vec<&str> = txt.trim().split('|').collect();
    let idx: Option<usize> = parts.first().and_then(|v| v.parse().ok());
    if parts.len() >= 4 {
        if let Some(w) = app.get_webview_window("main") {
            let mons = w.available_monitors().unwrap_or_default();
            let (x, y): (i32, i32) = (parts[2].parse().unwrap_or(i32::MIN), parts[3].parse().unwrap_or(i32::MIN));
            let name = parts[1];
            if let Some(i) = mons.iter().position(|m| m.name().map(|n| n.as_str()) == Some(name) && m.position().x == x && m.position().y == y) {
                return Some(i);
            }
            // Место надёжнее имени: Windows иногда перенумеровывает мониторы. (0,0) — всегда основной.
            if (x, y) != (0, 0) {
                if let Some(i) = mons.iter().position(|m| m.position().x == x && m.position().y == y) {
                    return Some(i);
                }
            }
            if let Some(i) = mons.iter().position(|m| m.name().map(|n| n.as_str()) == Some(name)) {
                return Some(i);
            }
            // Монитор выключен (например, телевизор): пока его нет — на основном, а вернётся — вернёмся и мы.
            return None;
        }
    }
    idx
}

fn save_monitor(app: &AppHandle, idx: usize) {
    if let Some(f) = monitor_file(app) {
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let mut line = idx.to_string();
        if let Some(m) = app.get_webview_window("main").and_then(|w| w.available_monitors().ok()).and_then(|v| v.get(idx).cloned()) {
            line = format!("{}|{}|{}|{}", idx, m.name().cloned().unwrap_or_default(), m.position().x, m.position().y);
        }
        let _ = std::fs::write(f, line);
    }
}

/// Растягивает главное окно на монитор idx (с 0); если такого нет — на основной.
fn place_on_monitor(app: &AppHandle, idx: usize) -> usize {
    let Some(w) = app.get_webview_window("main") else { return 0 };
    let mons = w.available_monitors().unwrap_or_default();
    let (i, m) = match mons.get(idx) {
        Some(m) => (idx, Some(m.clone())),
        None => {
            let prim = w.primary_monitor().ok().flatten();
            let pi = prim
                .as_ref()
                .and_then(|p| mons.iter().position(|m| m.position() == p.position()))
                .unwrap_or(0);
            (pi, prim)
        }
    };
    if let Some(m) = m {
        let p = m.position();
        let s = m.size();
        // На 1 px ниже, чтобы Windows не считала окно полноэкранным и не прятала панель задач.
        let _ = w.set_position(PhysicalPosition::new(p.x, p.y));
        let _ = w.set_size(PhysicalSize::new(s.width, s.height.saturating_sub(1)));
        *app.state::<Mon>().0.lock().unwrap() = (i, (p.x, p.y, s.width as i32, s.height as i32));
        eprintln!("[monitor] {} из {}: {}x{} @ {},{}", i + 1, mons.len(), s.width, s.height, p.x, p.y);
    }
    i
}

#[derive(serde::Serialize, Clone)]
struct MonInfo {
    name: String,
    w: u32,
    h: u32,
    primary: bool,
    /// Высота панели задач внизу этого монитора (физические пиксели).
    bar: i32,
}

#[tauri::command]
fn monitor_info(app: AppHandle) -> Option<MonInfo> {
    let w = app.get_webview_window("main")?;
    let (_, (x, y, mw, mh)) = *app.state::<Mon>().0.lock().unwrap();
    let mons = w.available_monitors().ok()?;
    let m = mons.iter().find(|m| m.position().x == x && m.position().y == y)?;
    let primary = w.primary_monitor().ok().flatten().map(|p| p.position() == m.position()).unwrap_or(false);
    let wa = m.work_area();
    let bar = (y + mh - (wa.position.y + wa.size.height as i32)).max(0);
    Some(MonInfo { name: m.name().cloned().unwrap_or_default(), w: mw as u32, h: mh as u32, primary, bar })
}

fn emit_monitor(app: &AppHandle) {
    if let Some(i) = monitor_info(app.clone()) {
        let _ = app.emit("monitor", i);
    }
}

/// Телевизор могут выключить, включить или сменить ему разрешение. Возвращаемся на выбранный монитор,
/// когда он появился; если пропал — переезжаем на основной, не меняя сохранённый выбор.
/// `pending` — прямоугольник с прошлой проверки: переезжаем, только когда он повторился (Windows успокоилась).
fn follow_monitor(app: &AppHandle, pending: &mut Option<(i32, i32, i32, i32)>) {
    let Some(w) = app.get_webview_window("main") else { return };
    let Ok(mons) = w.available_monitors() else { return };
    if mons.is_empty() {
        return;
    }
    let prim = w.primary_monitor().ok().flatten().and_then(|p| mons.iter().position(|m| m.position() == p.position()));
    // Запуск с --monitor сохраняет выбор, поэтому файл есть всегда; нет файла — ничего не трогаем.
    if monitor_file(app).map(|f| !f.exists()).unwrap_or(true) {
        return;
    }
    let Some(want) = load_monitor(app).filter(|i| *i < mons.len()).or(prim) else { return };
    let m = &mons[want];
    let rect = (m.position().x, m.position().y, m.size().width as i32, m.size().height as i32);
    if app.state::<Mon>().0.lock().unwrap().1 == rect {
        *pending = None;
        return;
    }
    if *pending != Some(rect) {
        *pending = Some(rect);
        return;
    }
    *pending = None;
    place_on_monitor(app, want);
    if app.state::<Wall>().0.load(Ordering::SeqCst) {
        place_wall(app);
    }
    emit_monitor(app);
}

fn move_to_next_monitor(app: &AppHandle) {
    let Some(w) = app.get_webview_window("main") else { return };
    let n = w.available_monitors().map(|m| m.len()).unwrap_or(1).max(1);
    let cur = app.state::<Mon>().0.lock().unwrap().0;
    let i = place_on_monitor(app, (cur + 1) % n);
    save_monitor(app, i);
    if app.state::<Wall>().0.load(Ordering::SeqCst) {
        place_wall(app);
    }
    emit_monitor(app);
}

// ---------------------------------------------------------------- «живые обои»

fn place_wall(app: &AppHandle) -> bool {
    let Some(wall) = app.get_webview_window("wall") else { return false };
    let (_, (x, y, w, h)) = *app.state::<Mon>().0.lock().unwrap();
    #[cfg(windows)]
    {
        let Ok(h0) = wall.hwnd() else { return false };
        let hwnd = win62::Win32::Foundation::HWND(h0.0);
        desktop::attach(hwnd, x, y, w, h)
    }
    #[cfg(not(windows))]
    {
        // Linux: обычное окно позади (для проверки на виртуальном экране).
        let _ = wall.set_position(PhysicalPosition::new(x, y));
        let _ = wall.set_size(PhysicalSize::new(w as u32, h as u32));
        let _ = wall.show();
        std::env::var("VITRUM_WALL_TEST").is_ok()
    }
}

fn ensure_wall(app: &AppHandle) -> bool {
    let st = app.state::<Wall>();
    if st.0.load(Ordering::SeqCst) && app.get_webview_window("wall").is_some() {
        return true;
    }
    if !cfg!(windows) && std::env::var("VITRUM_WALL_TEST").is_err() {
        return false;
    }
    if app.get_webview_window("wall").is_none() {
        let b = WebviewWindowBuilder::new(app, "wall", WebviewUrl::App("index.html".into()))
            .title("VITRUM Aether")
            .additional_browser_args("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required")
            .decorations(false)
            .skip_taskbar(true)
            .resizable(false)
            .focused(false)
            .shadow(false)
            .visible(false);
        if let Err(e) = b.build() {
            eprintln!("[wall] {e}");
            return false;
        }
    }
    let ok = place_wall(app);
    if let Some(w) = app.get_webview_window("wall") {
        let _ = w.set_ignore_cursor_events(true);
        if ok {
            let _ = w.show();
        } else {
            let _ = w.destroy();
        }
    }
    st.0.store(ok, Ordering::SeqCst);
    eprintln!("[wall] за значками: {ok}");
    let _ = app.emit("wall-state", ok);
    ok
}

fn drop_wall(app: &AppHandle) {
    app.state::<Wall>().0.store(false, Ordering::SeqCst);
    if let Some(w) = app.get_webview_window("wall") {
        #[cfg(windows)]
        if let Ok(h0) = w.hwnd() {
            desktop::detach(win62::Win32::Foundation::HWND(h0.0));
        }
        let _ = w.destroy();
        #[cfg(windows)]
        desktop::refresh_wallpaper();
    }
    let _ = app.emit("wall-state", false);
}

fn shutdown(app: &AppHandle) {
    drop_wall(app);
}

// ---------------------------------------------------------------- фоновые потоки

fn hit_thread(app: AppHandle) {
    std::thread::spawn(move || {
        let mut ignoring = true;
        loop {
            std::thread::sleep(Duration::from_millis(16));
            let Some(w) = app.get_webview_window("main") else { continue };
            let (Ok(cp), Ok(wp)) = (w.cursor_position(), w.outer_position()) else { continue };
            let sf = w.scale_factor().unwrap_or(1.0);
            let x = (cp.x - wp.x as f64) / sf;
            let y = (cp.y - wp.y as f64) / sf;
            let inside = app
                .state::<Hit>()
                .0
                .lock()
                .unwrap()
                .iter()
                .any(|r| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]);
            if inside == ignoring {
                ignoring = !inside;
                let _ = w.set_ignore_cursor_events(ignoring);
            }
        }
    });
}

/// Раз в секунду: автоскрытие в играх/видео на весь экран и восстановление «обоев» после перезапуска Explorer.
fn watch_thread(app: AppHandle) {
    std::thread::spawn(move || {
        let mut fs_prev = false;
        let mut tick = 0u32;
        let mut pending = None;
        loop {
            std::thread::sleep(Duration::from_millis(1000));
            tick += 1;
            if tick % 3 == 0 {
                follow_monitor(&app, &mut pending);
            }
            #[cfg(windows)]
            {
                let mon = app.state::<Mon>().0.lock().unwrap().1;
                let mut own = vec![];
                for l in ["main", "wall"] {
                    if let Some(w) = app.get_webview_window(l) {
                        if let Ok(h) = w.hwnd() {
                            own.push(h.0 as isize);
                        }
                    }
                }
                let fs = app.state::<AutoHide>().0.load(Ordering::SeqCst) && desktop::fullscreen_on(&own, mon);
                if fs != fs_prev {
                    fs_prev = fs;
                    let _ = app.emit("fullscreen", fs);
                    if let Some(w) = app.get_webview_window("main") {
                        let hid = app.state::<HiddenByFs>();
                        if fs && w.is_visible().unwrap_or(false) {
                            let _ = w.hide();
                            hid.0.store(true, Ordering::SeqCst);
                        } else if !fs && hid.0.swap(false, Ordering::SeqCst) {
                            let _ = w.show();
                        }
                    }
                }
                if tick % 3 == 0 && app.state::<Wall>().0.load(Ordering::SeqCst) {
                    if let Some(w) = app.get_webview_window("wall") {
                        if let Ok(h) = w.hwnd() {
                            if !desktop::attached(win62::Win32::Foundation::HWND(h.0)) {
                                eprintln!("[wall] переподключение");
                                place_wall(&app);
                            }
                        }
                    }
                }
            }
            #[cfg(not(windows))]
            {
                let _ = (&app, &mut fs_prev, tick);
            }
        }
    });
}

fn toggle_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        if w.is_visible().unwrap_or(true) {
            let _ = w.hide();
        } else {
            let _ = w.show();
        }
    }
}

fn show_and(app: &AppHandle, ev: &str) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
    }
    let _ = app.emit(ev, ());
}

fn main() {
    if icons::cli() {
        return;
    }
    use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
    let sc_porta = Shortcut::new(Some(Modifiers::ALT | Modifiers::SHIFT), Code::KeyP);
    let sc_widgets = Shortcut::new(Some(Modifiers::ALT | Modifiers::SHIFT), Code::KeyW);
    let sc_forma = Shortcut::new(Some(Modifiers::ALT | Modifiers::SHIFT), Code::KeyG);
    let sc_hide = Shortcut::new(Some(Modifiers::ALT | Modifiers::SHIFT), Code::KeyV);
    let (a, b, c, d) = (sc_porta, sc_widgets, sc_forma, sc_hide);

    tauri::Builder::default()
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--autostart"]),
        ))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, sc, ev| {
                    if ev.state() != ShortcutState::Pressed {
                        return;
                    }
                    if sc == &a {
                        show_and(app, "open-porta");
                    } else if sc == &b {
                        show_and(app, "toggle-widgets");
                    } else if sc == &c {
                        show_and(app, "open-forma");
                    } else if sc == &d {
                        toggle_main(app);
                    }
                })
                .build(),
        )
        .manage(Hit::default())
        .manage(Mon::default())
        .manage(Wall(AtomicBool::new(false)))
        .manage(AutoHide(AtomicBool::new(true)))
        .manage(HiddenByFs(AtomicBool::new(false)))
        .manage(Sys(Mutex::new(sysinfo::System::new())))
        .manage(Net(Mutex::new((sysinfo::Networks::new_with_refreshed_list(), std::time::Instant::now()))))
        .invoke_handler(tauri::generate_handler![
            set_hit_regions, quit_app, media_cmd, media_seek, media_select, media_no_web, search_files, platform, set_layer, wall_active, get_wallpaper,
            set_autohide, next_monitor, focus_main, list_apps, app_icon, launch_app, system_stats, steam_games, steam_art, monitor_info,
            icons_info, icons_preview, icons_apply, icons_public, icons_restore
        ])
        .setup(move |app| {
            let handle = app.handle().clone();

            for s in [sc_porta, sc_widgets, sc_forma, sc_hide] {
                if let Err(e) = app.global_shortcut().register(s) {
                    eprintln!("[hotkey] {e}");
                }
            }

            if let Some(w) = app.get_webview_window("main") {
                let arg = monitor_from_args();
                let idx = arg.or_else(|| load_monitor(&handle)).unwrap_or(usize::MAX);
                let i = place_on_monitor(&handle, idx);
                // Файл уже есть, а монитора нет — телевизор просто выключен: выбор не затираем.
                if arg.is_some() || !monitor_file(&handle).map(|f| f.exists()).unwrap_or(false) {
                    save_monitor(&handle, i);
                }
                let _ = w.set_ignore_cursor_events(true);
                if std::env::var("VITRUM_WALL_TEST").is_ok() {
                    let _ = w.hide();
                }
            }

            // Трей
            let toggle = MenuItem::with_id(app, "toggle", "Показать / скрыть  (Alt+Shift+V)", true, None::<&str>)?;
            let porta = MenuItem::with_id(app, "porta", "Porta — программы  (Alt+Shift+P)", true, None::<&str>)?;
            let widgets = MenuItem::with_id(app, "widgets", "Виджеты Fabrica  (Alt+Shift+W)", true, None::<&str>)?;
            let forma = MenuItem::with_id(app, "forma", "Настройки Forma  (Alt+Shift+G)", true, None::<&str>)?;
            let nextmon = MenuItem::with_id(app, "nextmon", "Следующий монитор", true, None::<&str>)?;
            let tv = MenuItem::with_id(app, "tv", "Подогнать под телевизор…", true, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let quit = MenuItem::with_id(app, "quit", "Выход", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&toggle, &porta, &widgets, &forma, &nextmon, &tv, &sep, &quit])?;
            let mut tray = TrayIconBuilder::new().tooltip("VITRUM").menu(&menu);
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.on_menu_event(|app, event| match event.id.as_ref() {
                "toggle" => toggle_main(app),
                "porta" => show_and(app, "open-porta"),
                "widgets" => show_and(app, "toggle-widgets"),
                "forma" => show_and(app, "open-forma"),
                "tv" => show_and(app, "open-tv"),
                "nextmon" => move_to_next_monitor(app),
                "quit" => {
                    shutdown(app);
                    app.exit(0)
                }
                _ => {}
            })
            .build(app)?;

            audio::start(handle.clone());
            #[cfg(windows)]
            media::start(handle.clone());
            #[cfg(windows)]
            notify::start(handle.clone());
            icons::start();
            hit_thread(handle.clone());
            watch_thread(handle);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("ошибка запуска VITRUM")
        .run(|app, ev| {
            if let tauri::RunEvent::ExitRequested { .. } = ev {
                shutdown(app);
            }
        });
}

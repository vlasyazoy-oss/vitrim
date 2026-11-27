//! Игры Steam: читаем локальные манифесты установленных игр (без входа в аккаунт и без сети).

use base64::Engine;
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Serialize, Clone)]
pub struct Game {
    pub appid: String,
    pub name: String,
    /// Путь для запуска: steam://rungameid/<appid>
    pub path: String,
}

fn steam_root() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use win62::core::w;
        use win62::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
        let mut buf = [0u16; 512];
        let mut len = (buf.len() * 2) as u32;
        let r = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Valve\\Steam"),
                w!("SteamPath"),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr() as *mut _),
                Some(&mut len),
            )
        };
        if r.is_ok() {
            let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
            let p = PathBuf::from(String::from_utf16_lossy(&buf[..n]).replace('/', "\\"));
            if p.exists() {
                return Some(p);
            }
        }
        for c in ["C:\\Program Files (x86)\\Steam", "C:\\Program Files\\Steam"] {
            if Path::new(c).exists() {
                return Some(c.into());
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        let h = std::env::var("HOME").ok()?;
        [".steam/steam", ".local/share/Steam"].iter().map(|x| Path::new(&h).join(x)).find(|p| p.exists())
    }
}

/// Значение "ключ" "значение" из текстового VDF/ACF.
fn vdf_values<'a>(text: &'a str, key: &str) -> Vec<&'a str> {
    let pat = format!("\"{key}\"");
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            let rest = l.strip_prefix(&pat)?.trim();
            rest.strip_prefix('"')?.strip_suffix('"')
        })
        .collect()
}

fn libraries(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![root.to_path_buf()];
    if let Ok(t) = std::fs::read_to_string(root.join("steamapps").join("libraryfolders.vdf")) {
        for p in vdf_values(&t, "path") {
            let pb = PathBuf::from(p.replace("\\\\", "\\"));
            if !out.contains(&pb) {
                out.push(pb);
            }
        }
    }
    out
}

const NOT_GAMES: &[&str] = &["228980", "1070560", "1391110", "1628350", "1493710", "250820"]; // Redistributables, Runtime, Proton и т.п.

pub fn games() -> Vec<Game> {
    let Some(root) = steam_root() else { return vec![] };
    let mut out: Vec<Game> = vec![];
    for lib in libraries(&root) {
        let Ok(rd) = std::fs::read_dir(lib.join("steamapps")) else { continue };
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if !(n.starts_with("appmanifest_") && n.ends_with(".acf")) {
                continue;
            }
            let Ok(t) = std::fs::read_to_string(e.path()) else { continue };
            let appid = vdf_values(&t, "appid").first().map(|s| s.to_string()).unwrap_or_default();
            let name = vdf_values(&t, "name").first().map(|s| s.to_string()).unwrap_or_default();
            // StateFlags 4 = полностью установлена; игры в процессе загрузки пропускаем.
            let flags: u32 = vdf_values(&t, "StateFlags").first().and_then(|s| s.parse().ok()).unwrap_or(4);
            let low = name.to_lowercase();
            if appid.is_empty()
                || name.is_empty()
                || flags & 4 == 0
                || NOT_GAMES.contains(&appid.as_str())
                || low.contains("redistributable")
                || low.contains("proton")
                || low.contains("steamworks")
                || low.contains("runtime")
            {
                continue;
            }
            if !out.iter().any(|g| g.appid == appid) {
                out.push(Game { path: format!("steam://rungameid/{appid}"), appid, name });
            }
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// Обложка игры из локального кэша Steam (вертикальная 600×900, иначе иконка/шапка).
pub fn art(appid: &str) -> Option<String> {
    let root = steam_root()?;
    let cache = root.join("appcache").join("librarycache");
    let mut cands: Vec<PathBuf> = vec![];
    // Новый формат кэша: librarycache/<appid>/...
    let dir = cache.join(appid);
    for f in ["library_600x900.jpg", "library_capsule.jpg", "header.jpg"] {
        cands.push(dir.join(f));
    }
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            if e.path().is_dir() {
                for f in ["library_600x900.jpg", "header.jpg"] {
                    cands.push(e.path().join(f));
                }
            }
        }
    }
    // Старый формат: librarycache/<appid>_library_600x900.jpg
    for f in ["library_600x900.jpg", "header.jpg", "icon.jpg"] {
        cands.push(cache.join(format!("{appid}_{f}")));
    }
    for c in cands {
        if let Ok(b) = std::fs::read(&c) {
            if b.len() > 100 {
                return Some(format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(&b)));
            }
        }
    }
    None
}

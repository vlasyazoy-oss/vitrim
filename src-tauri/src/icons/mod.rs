//! Custom Icons: перекрашивает настоящие значки рабочего стола и возвращает их как были.
//! Сами программы и файлы не меняются: ярлыку, папке или системному значку
//! подставляется другая картинка .ico, оригинал сохраняется рядом.

pub mod filter;
#[cfg(windows)]
mod win;

use base64::Engine;
use filter::Cfg;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Что показать в окне Custom Icons.
#[derive(Serialize, Default)]
pub struct Info {
    pub supported: bool,
    pub on: bool,
    pub cfg: Cfg,
    /// Значков, которые умеем менять без прав администратора, и сколько уже изменено.
    pub total: usize,
    pub done: usize,
    /// Общие ярлыки (для всех пользователей): их Windows меняет только с разрешения.
    pub public_total: usize,
    pub public_done: usize,
    /// Обычные файлы: отдельной картинки у них не бывает.
    pub files: usize,
    /// Не получилось изменить (имена).
    pub failed: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Shown {
    pub name: String,
    /// RGBA 96×96 в base64 — по картинке на каждую запрошенную настройку.
    pub px: Vec<String>,
}

/// Папка с оригиналами и готовыми значками.
pub fn dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    base.join("app.vitrum.desktop").join("icons")
}

pub fn info() -> Info {
    #[cfg(windows)]
    return win::info(&win::Env::real());
    #[cfg(not(windows))]
    Info::default()
}

pub fn preview(cfgs: &[Cfg], n: usize) -> Vec<Shown> {
    #[cfg(windows)]
    let src = win::originals(&win::Env::real(), n);
    #[cfg(not(windows))]
    let src: Vec<(String, Vec<u8>)> = vec![];
    let _ = n;
    src.into_iter()
        .map(|(name, m)| Shown {
            name,
            px: cfgs.iter().map(|c| base64::engine::general_purpose::STANDARD.encode(filter::preview(&m, c, 96))).collect(),
        })
        .collect()
}

pub fn apply(cfg: Cfg) -> Result<Info, String> {
    #[cfg(windows)]
    return win::apply(&win::Env::real(), Some(cfg));
    #[cfg(not(windows))]
    {
        let _ = cfg;
        Err("Значки меняются только в Windows".into())
    }
}

/// Общие ярлыки: один запрос прав администратора.
pub fn apply_public() -> Result<Info, String> {
    #[cfg(windows)]
    return win::elevate(&win::Env::real(), true);
    #[cfg(not(windows))]
    Err("Значки меняются только в Windows".into())
}

pub fn restore() -> Result<Info, String> {
    #[cfg(windows)]
    return win::restore(&win::Env::real(), false);
    #[cfg(not(windows))]
    Err("Значки меняются только в Windows".into())
}

/// Запуск программы с особыми аргументами: помощник с правами администратора и деинсталлятор.
pub fn cli() -> bool {
    #[cfg(windows)]
    {
        let a: Vec<String> = std::env::args().skip(1).collect();
        match a.first().map(|s| s.as_str()) {
            Some("--icons-public-apply") => win::public_apply(&win::Env::real()),
            Some("--icons-public-restore") => {
                win::public_restore(&win::Env::real(), a.get(1).map(PathBuf::from).unwrap_or_else(dir))
            }
            Some("--icons-uninstall") => {
                let _ = win::restore(&win::Env::real(), true);
            }
            _ => return false,
        }
        return true;
    }
    #[cfg(not(windows))]
    false
}

/// Новые ярлыки на рабочем столе сами получают выбранный стиль.
pub fn start() {
    #[cfg(windows)]
    std::thread::spawn(|| {
        let env = win::Env::real();
        win::unpause(&env);
        std::thread::sleep(std::time::Duration::from_secs(8));
        loop {
            win::sync(&env);
            std::thread::sleep(std::time::Duration::from_secs(30));
        }
    });
}

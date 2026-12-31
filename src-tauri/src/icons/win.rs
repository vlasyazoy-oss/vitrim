//! Windows-часть Custom Icons: ярлыки, папки, системные значки.
//!
//! Сначала всегда сохраняется оригинал (картинка, сам файл или прежнее значение), и только
//! потом что-то меняется. При возврате трогаем лишь то, где всё ещё стоит наша картинка:
//! если пользователь или программа успели поменять значок сами, их выбор остаётся.

use super::filter::{self, Cfg};
use super::Info;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use win62::core::{w, Interface, GUID, PCWSTR};
use win62::Win32::Foundation::*;
use win62::Win32::Graphics::Gdi::*;
use win62::Win32::Storage::FileSystem::*;
use win62::Win32::System::Com::*;
use win62::Win32::System::Registry::*;
use win62::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use win62::Win32::System::WindowsProgramming::{GetPrivateProfileStringW, WritePrivateProfileStringW};
use win62::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use win62::Win32::UI::Shell::*;
use win62::Win32::UI::WindowsAndMessaging::*;

const HIDDEN: u32 = 2;
const SYSTEM: u32 = 4;
const READONLY: u32 = 1;
const REPARSE: u32 = 0x400;

static LOCK: Mutex<()> = Mutex::new(());
static CACHE: Mutex<Option<HashMap<String, Vec<u8>>>> = Mutex::new(None);

/// Где что лежит. В тестах подменяется временными папками.
#[derive(Clone)]
pub struct Env {
    pub desktop: Option<PathBuf>,
    pub public: Option<PathBuf>,
    pub dir: PathBuf,
    pub shared: PathBuf,
    /// Раздел HKCU с системными значками.
    pub clsid: String,
}

impl Env {
    pub fn real() -> Env {
        com();
        Env {
            desktop: known(&FOLDERID_Desktop),
            public: known(&FOLDERID_PublicDesktop),
            dir: super::dir(),
            // Общим ярлыкам нужна картинка, которую видят и другие пользователи.
            shared: PathBuf::from(std::env::var("ProgramData").unwrap_or_else(|_| "C:\\ProgramData".into())).join("VITRUM\\icons"),
            clsid: "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\CLSID".into(),
        }
    }
    /// Куда складываются готовые .ico. Старые .url и desktop.ini хранят путь в кодировке системы,
    /// поэтому при нелатинском имени пользователя берём общую папку.
    fn ico(&self) -> PathBuf {
        let d = self.dir.join("ico");
        if d.to_string_lossy().is_ascii() { d } else { self.shared.join(id_of(&self.dir.to_string_lossy())) }
    }
    fn png(&self, id: &str) -> PathBuf {
        self.dir.join("orig").join(format!("{id}.png"))
    }
    fn bak(&self, id: &str) -> PathBuf {
        self.dir.join("orig").join(format!("{id}.bak"))
    }
    fn ours(&self, loc: &str) -> bool {
        let l = loc.to_lowercase();
        [&self.dir, &self.shared].iter().any(|d| l.starts_with(&d.to_string_lossy().to_lowercase()))
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Lnk,
    Url,
    Dir,
    Sys,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Item {
    id: String,
    kind: Kind,
    path: String,
    public: bool,
    /// Прежнее расположение значка (ярлыки).
    loc: String,
    idx: i32,
    /// Прежние атрибуты папки и её desktop.ini (None — файла не было).
    attr: u32,
    ini_attr: Option<u32>,
    /// Прежние значения реестра: имя → (значение, тип).
    vals: Vec<(String, Option<(String, u32)>)>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct State {
    on: bool,
    paused: bool,
    cfg: Cfg,
    items: Vec<Item>,
}

struct Target {
    id: String,
    kind: Kind,
    path: String,
    name: String,
    public: bool,
}

/// Системные значки: CLSID, название, стандартная картинка, виден ли по умолчанию.
const SYS: [(&str, &str, &str, bool); 5] = [
    ("{645FF040-5081-101B-9F08-00AA002F954E}", "Корзина", "", true),
    ("{20D04FE0-3AEA-1069-A2D8-08002B30309D}", "Этот компьютер", "%SystemRoot%\\System32\\imageres.dll,-109", false),
    ("{59031a47-3f72-44a7-89c5-5595fe6b30ee}", "Папка пользователя", "%SystemRoot%\\System32\\imageres.dll,-123", false),
    ("{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}", "Сеть", "%SystemRoot%\\System32\\imageres.dll,-25", false),
    ("{5399E694-6CE5-4D6C-8FCE-1D8870FDCBA0}", "Панель управления", "%SystemRoot%\\System32\\imageres.dll,-27", false),
];
const BIN_EMPTY: &str = "%SystemRoot%\\System32\\imageres.dll,-55";
const BIN_FULL: &str = "%SystemRoot%\\System32\\imageres.dll,-54";

// ---------------------------------------------------------------- мелочи

fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.as_ref().encode_wide().chain(Some(0)).collect()
}
fn text(b: &[u16]) -> String {
    String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())])
}
fn com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}
fn known(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s.map(PathBuf::from)
    }
}
fn id_of(path: &str) -> String {
    let h = path.to_lowercase().bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    format!("{h:016x}")
}
fn attrs(p: &Path) -> Option<u32> {
    std::fs::symlink_metadata(p).ok().map(|m| m.file_attributes())
}
fn set_attrs(p: &Path, a: u32) {
    unsafe {
        let a = if a == 0 { 0x80 } else { a };
        let _ = SetFileAttributesW(PCWSTR(wide(p).as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(a));
    }
}
/// Пишем рядом и переименовываем: обрыв питания не оставит половину файла.
fn write_safe(p: &Path, b: &[u8]) -> std::io::Result<()> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    let t = p.with_extension("tmp");
    std::fs::write(&t, b)?;
    std::fs::rename(&t, p)
}

fn load(env: &Env) -> State {
    std::fs::read(env.dir.join("state.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}
fn store(env: &Env, st: &State) -> Result<(), String> {
    let b = serde_json::to_vec_pretty(st).map_err(|e| e.to_string())?;
    write_safe(&env.dir.join("state.json"), &b).map_err(|e| format!("Не удалось сохранить оригиналы: {e}"))
}

// ---------------------------------------------------------------- что лежит на столе

/// Возвращает значки и число обычных файлов.
fn scan(env: &Env) -> (Vec<Target>, usize) {
    let (mut out, mut files) = (vec![], 0);
    for (i, (clsid, name, _, shown)) in SYS.iter().enumerate() {
        let hide = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\HideDesktopIcons\\NewStartPanel";
        let hidden = reg_dword(hide, clsid).map(|v| v != 0).unwrap_or(!shown);
        if !hidden {
            out.push(Target { id: format!("sys{i}"), kind: Kind::Sys, path: clsid.to_string(), name: name.to_string(), public: false });
        }
    }
    for (root, public) in [(&env.desktop, false), (&env.public, true)] {
        let Some(root) = root else { continue };
        let Ok(rd) = std::fs::read_dir(root) else { continue };
        let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        v.sort();
        for p in v {
            let a = attrs(&p).unwrap_or(HIDDEN);
            if a & HIDDEN != 0 {
                continue;
            }
            let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            let kind = if a & 0x10 != 0 {
                if public || a & REPARSE != 0 {
                    files += 1;
                    continue;
                }
                Kind::Dir
            } else if ext == "lnk" {
                Kind::Lnk
            } else if ext == "url" {
                Kind::Url
            } else {
                files += 1;
                continue;
            };
            let path = p.to_string_lossy().to_string();
            let name = if kind == Kind::Dir { p.file_name() } else { p.file_stem() };
            let name = name.map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            out.push(Target { id: id_of(&path), kind, path, name, public });
        }
    }
    (out, files)
}

// ---------------------------------------------------------------- чтение и запись значка

fn link(path: &str, mode: STGM) -> win62::core::Result<(IShellLinkW, IPersistFile)> {
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let f: IPersistFile = l.cast()?;
        f.Load(PCWSTR(wide(path).as_ptr()), mode)?;
        Ok((l, f))
    }
}

fn ini_get(file: &str, sec: PCWSTR, key: PCWSTR) -> String {
    let mut b = [0u16; 2048];
    unsafe {
        GetPrivateProfileStringW(sec, key, PCWSTR::null(), Some(&mut b), PCWSTR(wide(file).as_ptr()));
    }
    text(&b)
}
fn ini_set(file: &str, sec: PCWSTR, key: PCWSTR, v: Option<&str>) -> Result<(), String> {
    let v = v.map(wide);
    unsafe {
        WritePrivateProfileStringW(sec, key, v.as_ref().map(|v| PCWSTR(v.as_ptr())).unwrap_or(PCWSTR::null()), PCWSTR(wide(file).as_ptr()))
            .map_err(|e| e.message())
    }
}

fn get_loc(env: &Env, kind: Kind, path: &str) -> Result<(String, i32), String> {
    match kind {
        Kind::Lnk => {
            let (l, _) = link(path, STGM_READ).map_err(|e| e.message())?;
            let (mut b, mut i) = ([0u16; 1024], 0);
            unsafe { l.GetIconLocation(&mut b, &mut i).map_err(|e| e.message())? };
            Ok((text(&b), i))
        }
        Kind::Url => Ok((
            ini_get(path, w!("InternetShortcut"), w!("IconFile")),
            ini_get(path, w!("InternetShortcut"), w!("IconIndex")).trim().parse().unwrap_or(0),
        )),
        Kind::Dir => {
            let ini = format!("{path}\\desktop.ini");
            Ok((ini_get(&ini, w!(".ShellClassInfo"), w!("IconResource")), 0))
        }
        Kind::Sys => Ok((reg_get(&format!("{}\\{path}\\DefaultIcon", env.clsid), "").map(|v| v.0).unwrap_or_default(), 0)),
    }
}

fn set_link(kind: Kind, path: &str, loc: &str, idx: i32) -> Result<(), String> {
    match kind {
        Kind::Lnk => unsafe {
            let (l, f) = link(path, STGM_READWRITE).map_err(|e| e.message())?;
            l.SetIconLocation(PCWSTR(wide(loc).as_ptr()), idx).map_err(|e| e.message())?;
            f.Save(PCWSTR(wide(path).as_ptr()), true).map_err(|e| e.message())
        },
        _ => {
            // Через сам объект ярлыка: правку одного лишь файла Проводник не замечает.
            unsafe {
                let _ = (|| {
                    let l: IShellLinkW = CoCreateInstance(&CLSID_InternetShortcut, None, CLSCTX_INPROC_SERVER)?;
                    let f: IPersistFile = l.cast()?;
                    f.Load(PCWSTR(wide(path).as_ptr()), STGM_READWRITE)?;
                    l.SetIconLocation(PCWSTR(wide(loc).as_ptr()), idx)?;
                    f.Save(PCWSTR::null(), true)
                })();
            }
            let none = loc.is_empty();
            ini_set(path, w!("InternetShortcut"), w!("IconFile"), (!none).then_some(loc))?;
            ini_set(path, w!("InternetShortcut"), w!("IconIndex"), (!none).then_some(idx.to_string().as_str()))
        }
    }
}

fn set_dir(path: &str, ico: &str) -> Result<(), String> {
    let p = Path::new(path);
    let ini = p.join("desktop.ini");
    let old = attrs(&ini);
    if let Some(a) = old {
        tell_folder(path, &format!("{ico},0"));
        set_attrs(&ini, a & !(HIDDEN | SYSTEM | READONLY));
        let r = ini_set(&ini.to_string_lossy(), w!(".ShellClassInfo"), w!("IconResource"), Some(&format!("{ico},0")));
        set_attrs(&ini, a | HIDDEN | SYSTEM);
        r?;
    } else {
        // UTF-16, чтобы путь с кириллицей не испортился.
        let t = format!("\u{feff}[.ShellClassInfo]\r\nIconResource={ico},0\r\n");
        let b: Vec<u8> = t.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        std::fs::write(&ini, b).map_err(|e| e.to_string())?;
        set_attrs(&ini, HIDDEN | SYSTEM);
    }
    // Проводник читает desktop.ini только у папок с этим атрибутом.
    set_attrs(p, attrs(p).unwrap_or(0) | READONLY);
    Ok(())
}

/// Сообщает Проводнику о прежнем значке папки: просто заменённый desktop.ini он замечает не сразу.
fn tell_folder(path: &str, loc: &str) {
    let Some((file, idx)) = loc.rsplit_once(',') else { return };
    let mut f = wide(file);
    let mut s = SHFOLDERCUSTOMSETTINGS {
        dwSize: std::mem::size_of::<SHFOLDERCUSTOMSETTINGS>() as u32,
        dwMask: FCSM_ICONFILE,
        pszIconFile: win62::core::PWSTR(f.as_mut_ptr()),
        iIconIndex: idx.trim().parse().unwrap_or(0),
        ..Default::default()
    };
    unsafe {
        let _ = SHGetSetFolderCustomSettings(&mut s, PCWSTR(wide(path).as_ptr()), FCS_FORCEWRITE);
    }
}

// ---------------------------------------------------------------- реестр (HKCU)

fn reg_get(key: &str, name: &str) -> Option<(String, u32)> {
    let (mut b, mut t) = ([0u16; 2048], REG_VALUE_TYPE(0));
    let mut n = std::mem::size_of_val(&b) as u32 - 2;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(wide(key).as_ptr()),
            PCWSTR(wide(name).as_ptr()),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND,
            Some(&mut t),
            Some(b.as_mut_ptr() as _),
            Some(&mut n),
        )
    };
    (r == ERROR_SUCCESS).then(|| (text(&b), t.0))
}
fn reg_dword(key: &str, name: &str) -> Option<u32> {
    let (mut v, mut n) = (0u32, 4u32);
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(wide(key).as_ptr()),
            PCWSTR(wide(name).as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as _),
            Some(&mut n),
        )
    };
    (r == ERROR_SUCCESS).then_some(v)
}
fn reg_set(key: &str, name: &str, v: Option<(&str, u32)>) -> Result<(), String> {
    let (k, n) = (wide(key), wide(name));
    let r = unsafe {
        match v {
            Some((s, t)) => {
                let d = wide(s);
                RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr()), t, Some(d.as_ptr() as _), d.len() as u32 * 2)
            }
            None => match RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr())) {
                ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
                r => r,
            },
        }
    };
    if r == ERROR_SUCCESS { Ok(()) } else { Err(format!("реестр: {}", r.0)) }
}

fn bin_full() -> bool {
    let mut i = SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut i).is_ok() && i.i64NumItems > 0 }
}

// ---------------------------------------------------------------- картинка значка

/// HICON → холст 256×256. small: картинка лежит в углу и меньше холста.
unsafe fn draw(h: HICON, s: i32) -> Option<Vec<u8>> {
    let hdc = CreateCompatibleDC(None);
    let mut bmi = BITMAPINFO::default();
    bmi.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: s,
        biHeight: -s,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let len = (s * s * 4) as usize;
    let paint = |flags| -> Option<Vec<u8>> {
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let hbm = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let old = SelectObject(hdc, hbm.into());
        let ok = DrawIconEx(hdc, 0, 0, h, s, s, 0, None, flags).is_ok();
        let _ = GdiFlush();
        let v = std::slice::from_raw_parts(bits as *const u8, len).to_vec();
        SelectObject(hdc, old);
        let _ = DeleteObject(hbm.into());
        ok.then_some(v)
    };
    let mut v = paint(DI_NORMAL);
    if let Some(p) = v.as_mut() {
        if p.chunks(4).all(|c| c[3] == 0) {
            // Старые значки без альфы: прозрачность берём из маски (чёрное — непрозрачно).
            if let Some(m) = paint(DI_MASK) {
                p.chunks_mut(4).zip(m.chunks(4)).for_each(|(c, k)| c[3] = if k[0] == 0 { 255 } else { 0 });
            }
        } else {
            // GDI отдаёт цвет, уже умноженный на альфу.
            for c in p.chunks_mut(4) {
                let a = c[3] as u32;
                if a > 0 {
                    (0..3).for_each(|i| c[i] = (c[i] as u32 * 255 / a).min(255) as u8);
                }
            }
        }
        p.chunks_mut(4).for_each(|c| c.swap(0, 2));
    }
    let _ = DeleteDC(hdc);
    v.filter(|p| p.chunks(4).any(|c| c[3] > 0))
}

/// Значок файла, папки или ярлыка таким, каким его сейчас показывает Windows.
fn image_of(path: &str) -> Option<Vec<u8>> {
    unsafe {
        let mut sfi = SHFILEINFOW::default();
        let r = SHGetFileInfoW(
            PCWSTR(wide(path).as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX,
        );
        if r == 0 {
            return None;
        }
        let get = |list: i32, s: i32| {
            let il: IImageList = SHGetImageList(list).ok()?;
            let h = il.GetIcon(sfi.iIcon, ILD_TRANSPARENT.0).ok()?;
            let v = draw(h, s);
            let _ = DestroyIcon(h);
            v
        };
        let big = get(SHIL_JUMBO as i32, 256);
        // Если у программы нет крупной картинки, Windows кладёт мелкую в угол холста.
        let fits = big.as_ref().is_some_and(|v| (0..256 * 256).any(|i| (i % 256 >= 64 || i / 256 >= 64) && v[i * 4 + 3] > 0));
        if fits {
            return big;
        }
        get(SHIL_EXTRALARGE as i32, 48).map(|v| filter::to_master(&v, 48)).or(big)
    }
}

/// Картинка по строке вида «%SystemRoot%\…\imageres.dll,-55».
fn image_at(loc: &str) -> Option<Vec<u8>> {
    let mut b = [0u16; 1024];
    unsafe { win62::Win32::System::Environment::ExpandEnvironmentStringsW(PCWSTR(wide(loc).as_ptr()), Some(&mut b)) };
    let s = text(&b);
    let (file, idx) = match s.rsplit_once(',') {
        Some((f, i)) if i.trim().parse::<i32>().is_ok() => (f.to_string(), i.trim().parse().unwrap()),
        _ => (s.clone(), 0),
    };
    let mut h = HICON::default();
    unsafe {
        let _ = SHDefExtractIconW(PCWSTR(wide(file.trim_matches('"')).as_ptr()), idx, 0, Some(&mut h), None, 256);
        if h.is_invalid() {
            return None;
        }
        let v = draw(h, 256);
        let _ = DestroyIcon(h);
        v
    }
}

/// Имена картинок одного значка: у корзины их две, пустая и полная.
fn parts(t_id: &str) -> Vec<String> {
    if t_id == "sys0" { vec!["sys0e".into(), "sys0f".into()] } else { vec![t_id.into()] }
}

fn cache_put(id: &str, v: Vec<u8>) {
    CACHE.lock().unwrap().get_or_insert_with(HashMap::new).insert(id.into(), v);
}
fn cache_get(env: &Env, id: &str) -> Option<Vec<u8>> {
    if let Some(v) = CACHE.lock().unwrap().as_ref().and_then(|m| m.get(id)) {
        return Some(v.clone());
    }
    let v = filter::unpng(&std::fs::read(env.png(id)).ok()?)?;
    cache_put(id, v.clone());
    Some(v)
}

fn sys_loc(env: &Env, t: &Target, value: &str) -> String {
    let key = format!("{}\\{}\\DefaultIcon", env.clsid, t.path);
    let def = SYS.iter().find(|s| s.0 == t.path).map(|s| s.2).unwrap_or("");
    let def = match value {
        "full" => BIN_FULL,
        "empty" => BIN_EMPTY,
        _ => def,
    };
    reg_get(&key, value).map(|v| v.0).filter(|v| !v.is_empty() && !env.ours(v)).unwrap_or_else(|| def.into())
}

/// Оригинальные картинки значка (его текущий вид, если мы его ещё не трогали).
fn grab(env: &Env, t: &Target) -> Option<Vec<Vec<u8>>> {
    match t.kind {
        Kind::Sys if t.id == "sys0" => Some(vec![image_at(&sys_loc(env, t, "empty"))?, image_at(&sys_loc(env, t, "full"))?]),
        Kind::Sys => Some(vec![image_at(&sys_loc(env, t, ""))?]),
        _ => Some(vec![image_of(&t.path)?]),
    }
}

/// Запоминает всё, что нужно для возврата. Ничего на рабочем столе не меняет.
fn capture(env: &Env, t: &Target) -> Result<Item, String> {
    let (loc, idx) = get_loc(env, t.kind, &t.path)?;
    let mut it = Item {
        id: t.id.clone(),
        kind: t.kind,
        path: t.path.clone(),
        public: t.public,
        loc,
        idx,
        attr: 0,
        ini_attr: None,
        vals: vec![],
    };
    let imgs = grab(env, t).ok_or("нет картинки")?;
    let io = |e: std::io::Error| e.to_string();
    match t.kind {
        Kind::Lnk | Kind::Url => write_safe(&env.bak(&t.id), &std::fs::read(&t.path).map_err(io)?).map_err(io)?,
        Kind::Dir => {
            it.attr = attrs(Path::new(&t.path)).ok_or("нет папки")?;
            let ini = Path::new(&t.path).join("desktop.ini");
            it.ini_attr = attrs(&ini);
            if it.ini_attr.is_some() {
                write_safe(&env.bak(&t.id), &std::fs::read(&ini).map_err(io)?).map_err(io)?;
            }
        }
        Kind::Sys => {
            let key = format!("{}\\{}\\DefaultIcon", env.clsid, t.path);
            let names: &[&str] = if t.id == "sys0" { &["", "empty", "full"] } else { &[""] };
            it.vals = names.iter().map(|n| (n.to_string(), reg_get(&key, n))).collect();
        }
    }
    for (p, v) in parts(&t.id).iter().zip(imgs) {
        write_safe(&env.png(p), &filter::png(&v, filter::N)).map_err(io)?;
        cache_put(p, v);
    }
    Ok(it)
}

fn put(env: &Env, it: &Item, icos: &[String]) -> Result<(), String> {
    match it.kind {
        Kind::Lnk | Kind::Url => set_link(it.kind, &it.path, &icos[0], 0),
        Kind::Dir => set_dir(&it.path, &icos[0]),
        Kind::Sys => {
            let key = format!("{}\\{}\\DefaultIcon", env.clsid, it.path);
            let loc = |i: usize| format!("{},0", icos[i]);
            if icos.len() == 2 {
                reg_set(&key, "empty", Some((&loc(0), REG_SZ.0)))?;
                reg_set(&key, "full", Some((&loc(1), REG_SZ.0)))?;
                return reg_set(&key, "", Some((&loc(bin_full() as usize), REG_SZ.0)));
            }
            reg_set(&key, "", Some((&loc(0), REG_SZ.0)))
        }
    }
}

fn give_back(env: &Env, it: &Item) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    match it.kind {
        Kind::Lnk | Kind::Url => match std::fs::read(env.bak(&it.id)) {
            Ok(b) if !b.is_empty() => {
                if it.kind == Kind::Url {
                    let _ = set_link(it.kind, &it.path, &it.loc, it.idx);
                }
                std::fs::write(&it.path, b).map_err(io)
            }
            _ => set_link(it.kind, &it.path, &it.loc, it.idx),
        },
        Kind::Dir => {
            let (p, ini) = (Path::new(&it.path), Path::new(&it.path).join("desktop.ini"));
            set_attrs(&ini, 0);
            match it.ini_attr {
                Some(a) => {
                    let b = std::fs::read(env.bak(&it.id)).map_err(io)?;
                    tell_folder(&it.path, &it.loc);
                    set_attrs(&ini, 0);
                    std::fs::write(&ini, b).map_err(io)?;
                    set_attrs(&ini, a);
                }
                None => std::fs::remove_file(&ini).map_err(io)?,
            }
            set_attrs(p, it.attr);
            Ok(())
        }
        Kind::Sys => {
            let key = format!("{}\\{}\\DefaultIcon", env.clsid, it.path);
            for (n, v) in &it.vals {
                reg_set(&key, n, v.as_ref().map(|v| (v.0.as_str(), v.1)))?;
            }
            // Пока стояли наши значки, корзину могли очистить или наполнить.
            if let [(_, Some(_)), (_, Some(e)), (_, Some(f))] = &it.vals[..] {
                let v = if bin_full() { f } else { e };
                reg_set(&key, "", Some((&v.0, v.1)))?;
            }
            if it.vals.iter().all(|v| v.1.is_none()) {
                unsafe {
                    let _ = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(wide(&key).as_ptr()));
                }
            }
            Ok(())
        }
    }
}

/// Просит Проводник перечитать значки.
fn refresh<'a>(paths: impl Iterator<Item = &'a str>, stale: &[(String, i32)]) {
    unsafe {
        for p in paths {
            let w = wide(p);
            SHChangeNotify(SHCNE_ATTRIBUTES, SHCNF_PATHW, Some(w.as_ptr() as _), None);
            SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW, Some(w.as_ptr() as _), None);
        }
        // Картинки, которые Проводник ещё помнит: по постоянному пути или с прошлого вида значка.
        for (f, n) in stale {
            let w = wide(f);
            let i = Shell_GetCachedImageIndexW(PCWSTR(w.as_ptr()), *n, 0);
            if i >= 0 {
                SHUpdateImageW(PCWSTR(w.as_ptr()), *n, 0, i);
            }
        }
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
}

// ---------------------------------------------------------------- действия

fn summary(env: &Env, st: &State, failed: Vec<String>) -> Info {
    let (ts, files) = scan(env);
    let mut i = Info { supported: true, on: st.on, cfg: st.cfg.clone(), files, failed, ..Default::default() };
    for t in &ts {
        let ours = get_loc(env, t.kind, &t.path).map(|l| env.ours(&l.0)).unwrap_or(false);
        let (n, d) = if t.public { (&mut i.public_total, &mut i.public_done) } else { (&mut i.total, &mut i.done) };
        *n += 1;
        *d += ours as usize;
    }
    i
}

pub fn info(env: &Env) -> Info {
    com();
    let _g = LOCK.lock().unwrap();
    summary(env, &load(env), vec![])
}

/// Оригиналы для предпросмотра: сначала ярлыки, они самые разные.
pub fn originals(env: &Env, n: usize) -> Vec<(String, Vec<u8>)> {
    com();
    let _g = LOCK.lock().unwrap();
    let (mut ts, _) = scan(env);
    ts.sort_by_key(|t| match t.kind {
        Kind::Lnk | Kind::Url => 0,
        Kind::Sys => 1,
        Kind::Dir => 2,
    });
    // Хотя бы одна папка и корзина в наборе, если они есть.
    if ts.len() > n && n >= 4 {
        for (k, slot) in [(Kind::Sys, n - 1), (Kind::Dir, n - 2)] {
            if let Some(i) = ts.iter().position(|t| t.kind == k).filter(|&i| i > slot) {
                ts.swap(i, slot);
            }
        }
    }
    let mut out = vec![];
    for t in ts {
        if out.len() >= n {
            break;
        }
        let id = parts(&t.id).remove(0);
        let ours = get_loc(env, t.kind, &t.path).map(|l| env.ours(&l.0)).unwrap_or(false);
        let v = if ours { cache_get(env, &id) } else { grab(env, &t).map(|mut v| v.remove(0)) };
        if let Some(v) = v {
            out.push((t.name, v));
        }
    }
    out
}

/// cfg = None — только новые значки, с уже выбранным стилем.
pub fn apply(env: &Env, cfg: Option<Cfg>) -> Result<Info, String> {
    com();
    let _g = LOCK.lock().unwrap();
    let mut st = load(env);
    let all = cfg.is_some();
    if let Some(c) = cfg {
        st.cfg = c;
        st.on = true;
        st.paused = false;
    }
    let (ts, _) = scan(env);
    let (mut todo, mut failed) = (vec![], vec![]);
    for t in &ts {
        let ours = match get_loc(env, t.kind, &t.path) {
            Ok(l) => env.ours(&l.0),
            Err(_) => {
                failed.push(t.name.clone());
                continue;
            }
        };
        let known = st.items.iter().any(|i| i.id == t.id);
        if !ours && (all || !t.public) {
            match capture(env, t) {
                Ok(it) => {
                    st.items.retain(|i| i.id != t.id);
                    st.items.push(it);
                }
                Err(_) => {
                    failed.push(t.name.clone());
                    continue;
                }
            }
            todo.push(t);
        } else if ours && all && known {
            todo.push(t);
        }
    }
    if todo.is_empty() && !all {
        return Ok(Info::default());
    }
    // Оригиналы на диске раньше любых изменений.
    store(env, &st)?;

    let rev = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let mut stale: Vec<(String, i32)> = vec![];
    let made: Vec<_> = {
        // Рисуем в несколько потоков: значков на столе бывает и сотня.
        let jobs: Vec<(&&Target, Vec<(String, Vec<u8>)>)> = todo
            .iter()
            .map(|t| (t, parts(&t.id).into_iter().filter_map(|p| cache_get(env, &p).map(|v| (p, v))).collect()))
            .collect();
        let cfg = &st.cfg;
        std::thread::scope(|s| {
            let hs: Vec<_> = jobs
                .chunks(jobs.len().div_ceil(4).max(1))
                .map(|c| {
                    s.spawn(move || {
                        c.iter()
                            .map(|(t, im)| {
                                let mut icos = vec![];
                                for (p, m) in im {
                                    let f = match (t.public, t.kind) {
                                        (true, _) => env.shared.join(format!("{p}.ico")),
                                        // Проводник запоминает desktop.ini папки, поэтому её путь постоянный.
                                        (_, Kind::Dir) => env.ico().join(format!("{p}_dir.ico")),
                                        _ => env.ico().join(format!("{p}_{rev}.ico")),
                                    };
                                    write_safe(&f, &filter::ico(m, cfg)).ok()?;
                                    icos.push(f);
                                }
                                (icos.len() == parts(&t.id).len()).then_some(icos)
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        })
    };
    let mut touched = vec![];
    for (t, icos) in todo.iter().zip(made) {
        let it = st.items.iter().find(|i| i.id == t.id);
        let (Some(it), Some(icos)) = (it, icos) else {
            failed.push(t.name.clone());
            continue;
        };
        if t.public {
            stale.extend(icos.iter().map(|p| (p.to_string_lossy().to_string(), 0)));
            continue;
        }
        let names: Vec<String> = icos.iter().map(|p| p.to_string_lossy().to_string()).collect();
        if t.kind == Kind::Url {
            stale.extend(get_loc(env, t.kind, &t.path).ok().filter(|l| !l.0.is_empty()));
        }
        match put(env, it, &names) {
            Ok(()) => {
                touched.push(t.path.as_str());
                if t.kind == Kind::Dir {
                    stale.push((names[0].clone(), 0));
                }
                // Прежние версии картинки больше никому не нужны.
                for p in parts(&t.id) {
                    clean(&env.ico(), &format!("{p}_"), &names);
                }
            }
            Err(_) => failed.push(t.name.clone()),
        }
    }
    refresh(touched.into_iter(), &stale);
    Ok(summary(env, &st, failed))
}

fn clean(dir: &Path, prefix: &str, keep: &[String]) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if e.file_name().to_string_lossy().starts_with(prefix) && !keep.iter().any(|k| Path::new(k) == p) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// uninstall: стиль запоминается, чтобы после обновления программы он вернулся сам.
pub fn restore(env: &Env, uninstall: bool) -> Result<Info, String> {
    com();
    {
        let _g = LOCK.lock().unwrap();
        let mut st = load(env);
        if uninstall {
            st.paused = true;
        } else {
            st.on = false;
        }
        store(env, &st)?;
    }
    if load(env).items.iter().any(|i| i.public && is_ours(env, i)) {
        // Отказ от прав администратора не мешает вернуть остальное.
        let _ = elevate(env, false);
    }
    let _g = LOCK.lock().unwrap();
    let mut st = load(env);
    let (mut left, mut failed, mut touched, mut stale) = (vec![], vec![], vec![], vec![]);
    for it in st.items.drain(..) {
        let name = Path::new(&it.path).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        if it.kind == Kind::Url {
            stale.extend(get_loc(env, it.kind, &it.path).ok().filter(|l| env.ours(&l.0)));
        }
        if is_ours(env, &it) && (it.public || give_back(env, &it).is_err()) {
            failed.push(name);
            left.push(it);
            continue;
        }
        touched.push(it.path.clone());
        for p in parts(&it.id) {
            let _ = std::fs::remove_file(env.png(&p));
            let _ = std::fs::remove_file(env.shared.join(format!("{p}.ico")));
            clean(&env.ico(), &format!("{p}_"), &[]);
        }
        let _ = std::fs::remove_file(env.bak(&it.id));
    }
    st.items = left;
    store(env, &st)?;
    refresh(touched.iter().map(|s| s.as_str()), &stale);
    Ok(summary(env, &st, failed))
}

fn is_ours(env: &Env, it: &Item) -> bool {
    if it.kind == Kind::Sys {
        // Корзина сама переписывает основное значение, поэтому смотрим на все.
        let key = format!("{}\\{}\\DefaultIcon", env.clsid, it.path);
        return it.vals.iter().any(|(n, _)| reg_get(&key, n).is_some_and(|v| env.ours(&v.0)));
    }
    Path::new(&it.path).exists() && get_loc(env, it.kind, &it.path).map(|l| env.ours(&l.0)).unwrap_or(false)
}

pub fn unpause(env: &Env) {
    let _g = LOCK.lock().unwrap();
    let mut st = load(env);
    if st.paused {
        st.paused = false;
        let _ = store(env, &st);
    }
}

pub fn sync(env: &Env) {
    let st = {
        let _g = LOCK.lock().unwrap();
        load(env)
    };
    if st.on && !st.paused {
        let _ = apply(env, None);
    }
}

// ---------------------------------------------------------------- общие ярлыки (права администратора)

/// Запускает эту же программу с правами администратора и ждёт её.
pub fn elevate(env: &Env, on: bool) -> Result<Info, String> {
    com();
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let args = if on { "--icons-public-apply".to_string() } else { format!("--icons-public-restore \"{}\"", env.dir.display()) };
    let (f, a) = (wide(&exe), wide(&args));
    let mut i = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(f.as_ptr()),
        lpParameters: PCWSTR(a.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut i).map_err(|_| "Windows не дала разрешение, общие ярлыки остались как были".to_string())?;
        let ended = WaitForSingleObject(i.hProcess, 60_000) == WAIT_OBJECT_0;
        let mut code = 1;
        let _ = GetExitCodeProcess(i.hProcess, &mut code);
        let _ = CloseHandle(i.hProcess);
        if !ended {
            return Err("Общие ярлыки не успели измениться".into());
        }
    }
    let _g = LOCK.lock().unwrap();
    Ok(summary(env, &load(env), vec![]))
}

/// Работает с правами администратора, поэтому ничего не берёт на веру: меняет только картинку
/// у ярлыков, которые лежат прямо на общем рабочем столе.
pub fn public_apply(env: &Env) {
    let mut done = vec![];
    for t in scan(env).0.into_iter().filter(|t| t.public) {
        let ico = env.shared.join(format!("{}.ico", t.id));
        if ico.is_file() && set_link(t.kind, &t.path, &ico.to_string_lossy(), 0).is_ok() {
            done.push(t.path);
        }
    }
    refresh(done.iter().map(|s| s.as_str()), &[]);
}

pub fn public_restore(env: &Env, state_dir: PathBuf) {
    let st = load(&Env { dir: state_dir, ..env.clone() });
    let mut done = vec![];
    for t in scan(env).0.into_iter().filter(|t| t.public) {
        let ours = get_loc(env, t.kind, &t.path).map(|l| env.ours(&l.0)).unwrap_or(false);
        let Some(it) = st.items.iter().find(|i| i.id == t.id).filter(|_| ours) else { continue };
        if set_link(t.kind, &t.path, &it.loc, it.idx).is_ok() {
            done.push(t.path);
        }
    }
    refresh(done.iter().map(|s| s.as_str()), &[]);
}

#[cfg(test)]
#[path = "win_tests.rs"]
mod tests;

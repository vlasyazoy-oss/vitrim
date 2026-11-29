//! Название трека, обложка, позиция и управление плеером через системные медиасессии Windows (SMTC).
//! Работает с Spotify, браузерами, Яндекс.Музыкой и т.д.

use serde::Serialize;
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Mgr,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

#[derive(Serialize, Clone, Default)]
struct Media {
    present: bool,
    playing: bool,
    title: String,
    artist: String,
    /// Обложка как data URL — отправляется, пока не получена для текущего трека.
    art: Option<String>,
    /// Ключ трека.
    key: String,
    /// Позиция и длительность в секундах; pos_at — когда плеер сообщил позицию (unix, сек).
    pos: f64,
    dur: f64,
    pos_at: f64,
    can_seek: bool,
}

const TICKS: f64 = 10_000_000.0;
const EPOCH_1601: i64 = 116_444_736_000_000_000;

pub fn start(app: AppHandle) {
    std::thread::spawn(move || {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let mut last_key = String::new();
        let mut have_art = false;
        let mut tries = 0u32;
        loop {
            let mut m = read().unwrap_or_default();
            m.key = format!("{}\u{1}{}", m.title, m.artist);
            if m.key != last_key {
                last_key = m.key.clone();
                have_art = false;
                tries = 0;
            }
            // Браузеры и плееры часто отдают обложку с задержкой — пробуем до ~20 секунд.
            if m.present && !have_art && tries < 16 {
                tries += 1;
                m.art = art().ok().flatten();
                // Плеер не отдал обложку (например, YouTube в Firefox) — ищем её по названию трека в интернете.
                if m.art.is_none() && tries == 4 {
                    m.art = online_art(&m.title, &m.artist);
                }
                have_art = m.art.is_some();
                if !have_art {
                    m.art = None;
                }
            }
            let _ = app.emit("media", m);
            std::thread::sleep(Duration::from_millis(1200));
        }
    });
}

fn session() -> windows::core::Result<Session> {
    Mgr::RequestAsync()?.get()?.GetCurrentSession()
}

fn read() -> windows::core::Result<Media> {
    let s = session()?;
    let p = s.TryGetMediaPropertiesAsync()?.get()?;
    let info = s.GetPlaybackInfo()?;
    let playing = info.PlaybackStatus()? == Status::Playing;
    let can_seek = info.Controls().and_then(|c| c.IsPlaybackPositionEnabled()).unwrap_or(false);
    let mut m = Media {
        present: true,
        playing,
        title: p.Title()?.to_string(),
        artist: p.Artist()?.to_string(),
        can_seek,
        ..Default::default()
    };
    if let Ok(t) = s.GetTimelineProperties() {
        let start = t.StartTime().map(|x| x.Duration).unwrap_or(0);
        let end = t.EndTime().map(|x| x.Duration).unwrap_or(0);
        let pos = t.Position().map(|x| x.Duration).unwrap_or(0);
        m.dur = ((end - start).max(0)) as f64 / TICKS;
        m.pos = ((pos - start).max(0)) as f64 / TICKS;
        if let Ok(u) = t.LastUpdatedTime() {
            m.pos_at = (u.UniversalTime - EPOCH_1601) as f64 / TICKS;
        }
    }
    Ok(m)
}

fn art() -> windows::core::Result<Option<String>> {
    use base64::Engine;
    use windows::Storage::Streams::{DataReader, InputStreamOptions};
    let s = session()?;
    let p = s.TryGetMediaPropertiesAsync()?.get()?;
    let Ok(th) = p.Thumbnail() else { return Ok(None) };
    let st = th.OpenReadAsync()?.get()?;
    let ct = st.ContentType().map(|h| h.to_string()).unwrap_or_default();
    let size = st.Size().unwrap_or(0);
    let input = st.GetInputStreamAt(0)?;
    let r = DataReader::CreateDataReader(&input)?;
    let mut buf: Vec<u8> = vec![];
    // Если размер известен — читаем целиком за раз (так надёжнее для Firefox/Chrome).
    if size > 0 && size < 8_000_000 {
        if let Ok(n) = r.LoadAsync(size as u32).and_then(|op| op.get()) {
            let mut chunk = vec![0u8; n as usize];
            if r.ReadBytes(&mut chunk).is_ok() {
                buf = chunk;
            }
        }
    }
    r.SetInputStreamOptions(InputStreamOptions::Partial)?;
    // Размер потока у некоторых плееров не известен заранее — читаем кусками.
    while buf.is_empty() {
        let n = r.LoadAsync(64 * 1024)?.get()?;
        if n == 0 {
            break;
        }
        let mut chunk = vec![0u8; n as usize];
        r.ReadBytes(&mut chunk)?;
        buf.extend_from_slice(&chunk);
        if buf.len() > 8_000_000 {
            return Ok(None);
        }
        loop {
            let n = r.LoadAsync(64 * 1024)?.get()?;
            if n == 0 {
                break;
            }
            let mut chunk = vec![0u8; n as usize];
            r.ReadBytes(&mut chunk)?;
            buf.extend_from_slice(&chunk);
            if buf.len() > 8_000_000 {
                return Ok(None);
            }
        }
        break;
    }
    if buf.len() < 64 {
        return Ok(None);
    }
    let mime = if ct.starts_with("image/") {
        ct
    } else if buf.starts_with(&[0x89, b'P']) {
        "image/png".into()
    } else {
        "image/jpeg".into()
    };
    Ok(Some(format!("data:{};base64,{}", mime, base64::engine::general_purpose::STANDARD.encode(&buf))))
}

fn http_get(url: &str) -> windows::core::Result<Vec<u8>> {
    use windows::Foundation::Uri;
    use windows::Storage::Streams::DataReader;
    use windows::Web::Http::HttpClient;
    let c = HttpClient::new()?;
    let b = c.GetBufferAsync(&Uri::CreateUri(&windows::core::HSTRING::from(url))?)?.get()?;
    let r = DataReader::FromBuffer(&b)?;
    let mut v = vec![0u8; b.Length()? as usize];
    r.ReadBytes(&mut v)?;
    Ok(v)
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            b' ' => "+".into(),
            _ => format!("%{:02X}", b),
        })
        .collect()
}

/// Убираем из названия мусор вроде «(Official Video)», «[HD]», «lyrics».
fn clean(t: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for ch in t.chars() {
        match ch {
            '(' | '[' | '【' => depth += 1,
            ')' | ']' | '】' => depth = (depth - 1).max(0),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    let low = out.to_lowercase();
    let mut s = out.clone();
    for junk in ["official video", "official audio", "music video", "lyrics", "lyric video", " hd", " 4k", "full album"] {
        if let Some(i) = low.find(junk).filter(|&i| i > 0 && out.is_char_boundary(i)) {
            s = out[..i].to_string();
            break;
        }
    }
    s.replace(['|', '/', '_'], " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Поиск обложки по названию через iTunes Search API.
fn online_art(title: &str, artist: &str) -> Option<String> {
    use base64::Engine;
    let t = clean(title);
    if t.len() < 2 {
        return None;
    }
    let a = artist.trim_end_matches(" - Topic").trim();
    let mut terms = vec![];
    if !a.is_empty() && !t.to_lowercase().contains(&a.to_lowercase()) {
        terms.push(format!("{} {}", a, t));
    }
    terms.push(t.clone());
    for term in terms {
        for entity in ["song", "album"] {
            let url = format!("https://itunes.apple.com/search?media=music&limit=1&entity={}&term={}", entity, enc(&term));
            let Ok(body) = http_get(&url) else { continue };
            let Ok(j) = serde_json::from_slice::<serde_json::Value>(&body) else { continue };
            let Some(u) = j["results"][0]["artworkUrl100"].as_str() else { continue };
            let big = u.replace("100x100bb", "600x600bb");
            if let Ok(img) = http_get(&big).or_else(|_| http_get(u)) {
                if img.len() > 64 {
                    return Some(format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(&img)));
                }
            }
        }
    }
    None
}

pub fn command(cmd: &str) {
    if let Ok(s) = session() {
        match cmd {
            "toggle" => {
                let _ = s.TryTogglePlayPauseAsync();
            }
            "next" => {
                let _ = s.TrySkipNextAsync();
            }
            "prev" => {
                let _ = s.TrySkipPreviousAsync();
            }
            _ => {}
        }
    }
}

/// Перемотка системного плеера, секунды от начала трека.
pub fn seek(sec: f64) {
    if let Ok(s) = session() {
        let start = s.GetTimelineProperties().and_then(|t| t.StartTime()).map(|x| x.Duration).unwrap_or(0);
        let _ = s.TryChangePlaybackPositionAsync(start + (sec.max(0.0) * TICKS) as i64);
    }
}

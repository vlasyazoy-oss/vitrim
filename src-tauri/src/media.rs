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
    let input = st.GetInputStreamAt(0)?;
    let r = DataReader::CreateDataReader(&input)?;
    r.SetInputStreamOptions(InputStreamOptions::Partial)?;
    // Размер потока у некоторых плееров не известен заранее — читаем кусками.
    let mut buf: Vec<u8> = vec![];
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

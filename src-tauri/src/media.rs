//! Название трека и управление плеером через системные медиасессии Windows (SMTC).
//! Работает с Spotify, браузером, Яндекс.Музыкой и т.д.

use serde::Serialize;
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use windows::Media::Control::{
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
    /// Обложка как data URL — отправляется только когда сменился трек.
    art: Option<String>,
    /// Ключ трека (меняется вместе с обложкой).
    key: String,
}

pub fn start(app: AppHandle) {
    std::thread::spawn(move || {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let mut last_key = String::new();
        let mut tries = 0;
        loop {
            let mut m = read().unwrap_or_default();
            m.key = format!("{}\u{1}{}", m.title, m.artist);
            // Обложку читаем при смене трека (и ещё пару раз: плееры часто отдают её с задержкой).
            if m.present && (m.key != last_key || tries < 3) {
                if m.key != last_key {
                    tries = 0;
                }
                tries += 1;
                m.art = art().ok().flatten();
                if m.art.is_some() {
                    tries = 3;
                }
                last_key = m.key.clone();
            }
            let _ = app.emit("media", m);
            std::thread::sleep(Duration::from_millis(1200));
        }
    });
}

fn read() -> windows::core::Result<Media> {
    let mgr = Mgr::RequestAsync()?.get()?;
    let s = mgr.GetCurrentSession()?;
    let p = s.TryGetMediaPropertiesAsync()?.get()?;
    let playing = s.GetPlaybackInfo()?.PlaybackStatus()? == Status::Playing;
    Ok(Media {
        present: true,
        playing,
        title: p.Title()?.to_string(),
        artist: p.Artist()?.to_string(),
        ..Default::default()
    })
}

fn art() -> windows::core::Result<Option<String>> {
    use base64::Engine;
    use windows::Storage::Streams::DataReader;
    let mgr = Mgr::RequestAsync()?.get()?;
    let s = mgr.GetCurrentSession()?;
    let p = s.TryGetMediaPropertiesAsync()?.get()?;
    let Ok(th) = p.Thumbnail() else { return Ok(None) };
    let st = th.OpenReadAsync()?.get()?;
    let size = st.Size()? as u32;
    if size == 0 || size > 8_000_000 {
        return Ok(None);
    }
    let ct = st.ContentType().map(|h| h.to_string()).unwrap_or_default();
    let input = st.GetInputStreamAt(0)?;
    let r = DataReader::CreateDataReader(&input)?;
    let n = r.LoadAsync(size)?.get()?;
    let mut buf = vec![0u8; n as usize];
    r.ReadBytes(&mut buf)?;
    let mime = if ct.starts_with("image/") { ct } else if buf.starts_with(&[0x89, b'P']) { "image/png".into() } else { "image/jpeg".into() };
    Ok(Some(format!("data:{};base64,{}", mime, base64::engine::general_purpose::STANDARD.encode(&buf))))
}

pub fn command(cmd: &str) {
    if let Ok(mgr) = Mgr::RequestAsync().and_then(|a| a.get()) {
        if let Ok(s) = mgr.GetCurrentSession() {
            match cmd {
                "toggle" => { let _ = s.TryTogglePlayPauseAsync(); }
                "next" => { let _ = s.TrySkipNextAsync(); }
                "prev" => { let _ = s.TrySkipPreviousAsync(); }
                _ => {}
            }
        }
    }
}

//! Захват системного звука (WASAPI loopback через cpal) и FFT.
//! Каждые ~16 мс отправляет во фронтенд событие "audio" с 1024 байтами спектра
//! (формат как у AnalyserNode.getByteFrequencyData в браузере).

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream};
use realfft::RealFftPlanner;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

const N: usize = 2048;

pub fn start(app: AppHandle) {
    std::thread::spawn(move || loop {
        if let Err(e) = run(&app) {
            eprintln!("[audio] {e}");
        }
        std::thread::sleep(Duration::from_secs(2));
    });
}

type Buf = Arc<Mutex<VecDeque<f32>>>;

fn build<T>(
    dev: &cpal::Device,
    cfg: &cpal::StreamConfig,
    buf: Buf,
    last: Arc<Mutex<Instant>>,
    failed: Arc<AtomicBool>,
) -> Result<Stream, cpal::BuildStreamError>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let ch = cfg.channels as usize;
    dev.build_input_stream(
        cfg,
        move |data: &[T], _| {
            let mut b = buf.lock().unwrap();
            for frame in data.chunks(ch.max(1)) {
                let mut s = 0.0f32;
                for x in frame {
                    s += (*x).to_sample::<f32>();
                }
                b.push_back(s / ch.max(1) as f32);
            }
            while b.len() > N * 2 {
                b.pop_front();
            }
            *last.lock().unwrap() = Instant::now();
        },
        move |e| {
            eprintln!("[audio] stream error: {e}");
            failed.store(true, Ordering::SeqCst);
        },
        None,
    )
}

fn run(app: &AppHandle) -> Result<(), String> {
    let host = cpal::default_host();
    // На Windows input-поток, открытый на устройстве вывода, = WASAPI loopback.
    let dev = host.default_output_device().ok_or("нет устройства вывода")?;
    let name = dev.name().unwrap_or_default();
    let cfg = dev.default_output_config().map_err(|e| e.to_string())?;
    let sc: cpal::StreamConfig = cfg.clone().into();

    let buf: Buf = Arc::new(Mutex::new(VecDeque::with_capacity(N * 2)));
    let last = Arc::new(Mutex::new(Instant::now()));
    let failed = Arc::new(AtomicBool::new(false));

    let stream = match cfg.sample_format() {
        SampleFormat::F32 => build::<f32>(&dev, &sc, buf.clone(), last.clone(), failed.clone()),
        SampleFormat::I16 => build::<i16>(&dev, &sc, buf.clone(), last.clone(), failed.clone()),
        SampleFormat::I32 => build::<i32>(&dev, &sc, buf.clone(), last.clone(), failed.clone()),
        SampleFormat::U16 => build::<u16>(&dev, &sc, buf.clone(), last.clone(), failed.clone()),
        other => return Err(format!("неподдерживаемый формат: {other:?}")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    eprintln!("[audio] loopback: {name}");

    let mut planner = RealFftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(N);
    let mut input = fft.make_input_vec();
    let mut spec = fft.make_output_vec();
    let window: Vec<f32> = (0..N)
        .map(|i| {
            let x = i as f32 / N as f32;
            0.42 - 0.5 * (std::f32::consts::TAU * x).cos() + 0.08 * (2.0 * std::f32::consts::TAU * x).cos()
        })
        .collect();
    let mut smooth = vec![0.0f32; N / 2];
    let mut out = vec![0u8; N / 2];
    let mut check = Instant::now();

    loop {
        std::thread::sleep(Duration::from_millis(16));
        if failed.load(Ordering::SeqCst) {
            return Err("поток прерван".into());
        }
        if check.elapsed() > Duration::from_secs(2) {
            check = Instant::now();
            let cur = host.default_output_device().and_then(|d| d.name().ok()).unwrap_or_default();
            if cur != name {
                return Err("сменилось устройство вывода".into());
            }
        }
        // WASAPI loopback молчит, когда ничего не играет — подставляем тишину.
        if last.lock().unwrap().elapsed() > Duration::from_millis(120) {
            let mut b = buf.lock().unwrap();
            for _ in 0..(N / 4) {
                b.push_back(0.0);
            }
            while b.len() > N * 2 {
                b.pop_front();
            }
        }
        {
            let b = buf.lock().unwrap();
            if b.len() < N {
                continue;
            }
            let skip = b.len() - N;
            for (i, s) in b.iter().skip(skip).enumerate() {
                input[i] = *s * window[i];
            }
        }
        if fft.process(&mut input, &mut spec).is_err() {
            continue;
        }
        for k in 0..N / 2 {
            let m = spec[k].norm() / N as f32;
            smooth[k] = 0.72 * smooth[k] + 0.28 * m;
            let db = 20.0 * smooth[k].max(1e-9).log10();
            out[k] = (((db + 100.0) / 70.0) * 255.0).clamp(0.0, 255.0) as u8;
        }
        let _ = app.emit("audio", out.clone());
    }
}

//! Фильтры значков: чистая работа с пикселями, без Windows.
//! Всё считается на холсте 256×256 (RGBA, не умноженный на альфу), потом уменьшается.

use serde::{Deserialize, Serialize};

pub const N: usize = 256;
const SIZES: [usize; 10] = [256, 128, 96, 64, 48, 40, 32, 24, 20, 16];
const GRID: usize = 24;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Cfg {
    /// orig | bw | glass | outline | silhouette | neon | duo | pixel
    pub preset: String,
    /// Оттенок, 0..360.
    pub hue: f32,
    /// Сила цвета, 0..1.
    pub tint: f32,
    /// Непрозрачность, 0..1.
    pub alpha: f32,
}

impl Default for Cfg {
    fn default() -> Self {
        Cfg { preset: "bw".into(), hue: 210.0, tint: 0.0, alpha: 1.0 }
    }
}

type Px = [f32; 4];

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn lum(p: &Px) -> f32 {
    0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2]
}

fn hsl(h: f32, s: f32, l: f32) -> [f32; 3] {
    let a = s * l.min(1.0 - l);
    let f = |n: f32| {
        let k = (n + h.rem_euclid(360.0) / 30.0) % 12.0;
        l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    [f(0.0), f(8.0), f(4.0)]
}

/// Картинка с+w×h → n×n усреднением по площади (в умноженной альфе, чтобы не было каймы).
fn resample(src: &[Px], w: usize, n: usize) -> Vec<Px> {
    if w == n {
        return src.to_vec();
    }
    let k = w as f32 / n as f32;
    let spans: Vec<Vec<(usize, f32)>> = (0..n)
        .map(|i| {
            if n > w {
                // Увеличение: линейная интерполяция.
                let c = ((i as f32 + 0.5) * k - 0.5).clamp(0.0, (w - 1) as f32);
                let a = c.floor() as usize;
                let f = c - a as f32;
                return vec![(a, 1.0 - f), ((a + 1).min(w - 1), f)];
            }
            let (a, b) = (i as f32 * k, (i + 1) as f32 * k);
            (a.floor() as usize..(b.ceil() as usize).min(w))
                .map(|j| (j, ((j + 1) as f32).min(b) - (j as f32).max(a)))
                .collect()
        })
        .collect();
    let mut out = vec![[0.0; 4]; n * n];
    for y in 0..n {
        for x in 0..n {
            let (mut c, mut ws) = ([0.0f32; 4], 0.0);
            for &(sy, wy) in &spans[y] {
                for &(sx, wx) in &spans[x] {
                    let (p, q) = (&src[sy * w + sx], wx * wy);
                    for i in 0..3 {
                        c[i] += p[i] * p[3] * q;
                    }
                    c[3] += p[3] * q;
                    ws += q;
                }
            }
            if c[3] > 0.0 {
                out[y * n + x] = [c[0] / c[3], c[1] / c[3], c[2] / c[3], c[3] / ws];
            }
        }
    }
    out
}

fn to_f(b: &[u8]) -> Vec<Px> {
    b.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]].map(|v| v as f32 / 255.0)).collect()
}
fn to_u8(v: &[Px]) -> Vec<u8> {
    v.iter().flat_map(|p| p.map(|c| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)).collect()
}

/// Приводит квадратную картинку к холсту 256×256.
pub fn to_master(rgba: &[u8], w: usize) -> Vec<u8> {
    to_u8(&resample(&to_f(rgba), w, N))
}

/// Уменьшает значок внутри холста, чтобы линии и свечение не обрезались по краю.
fn inset(src: &[Px], n: usize) -> Vec<Px> {
    let s = resample(src, N, n);
    let o = (N - n) / 2;
    let mut out = vec![[0.0; 4]; N * N];
    for y in 0..n {
        out[(y + o) * N + o..(y + o) * N + o + n].copy_from_slice(&s[y * n..y * n + n]);
    }
    out
}

fn blur1(v: &[f32], r: usize) -> Vec<f32> {
    // Три прохода «коробкой» почти неотличимы от гауссова размытия.
    let mut a = v.to_vec();
    let mut b = vec![0.0; a.len()];
    let k = 1.0 / (2 * r + 1) as f32;
    for _ in 0..3 {
        for horizontal in [true, false] {
            for i in 0..N {
                let at = |j: isize| -> usize {
                    let j = j as usize;
                    if horizontal { i * N + j } else { j * N + i }
                };
                let get = |j: isize| if j < 0 || j >= N as isize { 0.0 } else { a[at(j)] };
                let mut s: f32 = (-(r as isize)..=r as isize).map(get).sum();
                for j in 0..N as isize {
                    b[at(j)] = s * k;
                    s += get(j + r as isize + 1) - get(j - r as isize);
                }
            }
            std::mem::swap(&mut a, &mut b);
        }
    }
    a
}

/// Контурный рисунок: 0..1 на пиксель, линии толщиной ~2·radius.
fn lines(src: &[Px], radius: f32) -> Vec<f32> {
    let ch: Vec<Vec<f32>> = (0..4)
        .map(|c| blur1(&src.iter().map(|p| if c == 3 { p[3] } else { p[c] * p[3] }).collect::<Vec<_>>(), 2))
        .collect();
    let mut mag = vec![0.0f32; N * N];
    let mut dir = vec![(0.0f32, 0.0f32); N * N];
    for y in 1..N - 1 {
        for x in 1..N - 1 {
            let i = y * N + x;
            for (c, v) in ch.iter().enumerate() {
                let gx = v[i + 1] - v[i - 1] + 0.5 * (v[i + 1 - N] - v[i - 1 - N] + v[i + 1 + N] - v[i - 1 + N]);
                let gy = v[i + N] - v[i - N] + 0.5 * (v[i + N - 1] - v[i - N - 1] + v[i + N + 1] - v[i - N + 1]);
                let m = (gx * gx + gy * gy).sqrt() * if c == 3 { 1.6 } else { 1.0 };
                if m > mag[i] {
                    mag[i] = m;
                    dir[i] = (gx, gy);
                }
            }
        }
    }
    let top = mag.iter().cloned().fold(0.0, f32::max);
    let (hi, lo) = ((top * 0.24).max(0.03), (top * 0.10).max(0.015));
    // Оставляем только гребни (по одному пикселю на линию).
    let mut thin = vec![false; N * N];
    for y in 2..N - 2 {
        for x in 2..N - 2 {
            let i = y * N + x;
            if mag[i] < lo {
                continue;
            }
            let (gx, gy) = dir[i];
            let l = (gx * gx + gy * gy).sqrt().max(1e-6);
            let s = (x as f32, y as f32);
            let at = |k: f32| {
                let (fx, fy) = (s.0 + gx / l * k, s.1 + gy / l * k);
                let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
                let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
                let j = y0 * N + x0;
                mix(mix(mag[j], mag[j + 1], tx), mix(mag[j + N], mag[j + N + 1], tx), ty)
            };
            thin[i] = mag[i] >= at(1.0) && mag[i] > at(-1.0);
        }
    }
    // Связные линии: нужна хотя бы одна сильная точка и заметная длина.
    let mut seen = vec![false; N * N];
    let mut out = vec![0.0f32; N * N];
    let r = radius.ceil() as isize + 1;
    for s in 0..N * N {
        if !thin[s] || seen[s] {
            continue;
        }
        let (mut comp, mut i) = (vec![s], 0);
        seen[s] = true;
        let mut strong = false;
        while i < comp.len() {
            let p = comp[i];
            i += 1;
            strong |= mag[p] >= hi;
            for d in [-1 - N as isize, -(N as isize), 1 - N as isize, -1, 1, N as isize - 1, N as isize, N as isize + 1] {
                let q = (p as isize + d) as usize;
                if thin[q] && !seen[q] {
                    seen[q] = true;
                    comp.push(q);
                }
            }
        }
        if !strong || comp.len() < 26 {
            continue;
        }
        for p in comp {
            let (px, py) = ((p % N) as isize, (p / N) as isize);
            for dy in -r..=r {
                for dx in -r..=r {
                    let (x, y) = (px + dx, py + dy);
                    if x < 0 || y < 0 || x >= N as isize || y >= N as isize {
                        continue;
                    }
                    let v = (radius + 0.5 - ((dx * dx + dy * dy) as f32).sqrt()).clamp(0.0, 1.0);
                    let q = y as usize * N + x as usize;
                    out[q] = out[q].max(v);
                }
            }
        }
    }
    out
}

/// Границы яркости значка (5-й и 95-й процентили).
fn levels(src: &[Px]) -> (f32, f32) {
    let mut v: Vec<f32> = src.iter().filter(|p| p[3] > 0.5).map(lum).collect();
    if v.is_empty() {
        return (0.0, 1.0);
    }
    v.sort_by(|a, b| a.total_cmp(b));
    (v[v.len() / 20], v[v.len() - 1 - v.len() / 20])
}

struct Styled {
    px: Vec<Px>,
    /// Мелкие размеры: во сколько раз усилить тонкие линии.
    thin: bool,
    pixel: bool,
}

fn style(master: &[u8], cfg: &Cfg) -> Styled {
    let src = to_f(master);
    let t = hsl(cfg.hue, 0.82, 0.62);
    // Для линий и силуэта цвет берём как есть, для картинки — по её светам и теням.
    let flat = |c: [f32; 3]| [0, 1, 2].map(|i| mix(c[i], t[i], cfg.tint));
    let toned = |c: [f32; 3]| {
        let l = lum(&[c[0], c[1], c[2], 1.0]);
        [0, 1, 2].map(|i| {
            let d = if l < 0.6 { t[i] * l / 0.6 } else { mix(t[i], 1.0, (l - 0.6) / 0.4 * 0.85) };
            mix(c[i], d, cfg.tint)
        })
    };
    let (mut thin, mut pixel) = (false, false);
    let mut px: Vec<Px> = match cfg.preset.as_str() {
        "bw" | "duo" => {
            let (lo, hi) = levels(&src);
            // Лёгкая растяжка контраста, чтобы чб не выглядел серым.
            let (a, b) = (lo * 0.5, 1.0 - (1.0 - hi) * 0.5);
            src.iter()
                .map(|p| {
                    let l = ((lum(p) - a) / (b - a).max(0.05)).clamp(0.0, 1.0);
                    let c = toned([l; 3]);
                    [c[0], c[1], c[2], p[3]]
                })
                .collect()
        }
        "glass" => {
            let s = inset(&src, 244);
            let a: Vec<f32> = s.iter().map(|p| p[3]).collect();
            let soft = blur1(&a, 2);
            s.iter()
                .enumerate()
                .map(|(i, p)| {
                    if p[3] <= 0.0 {
                        return [0.0; 4];
                    }
                    let (x, y) = ((i % N) as f32 / N as f32 - 0.5, (i / N) as f32 / N as f32);
                    let l = lum(p);
                    let c = toned([0, 1, 2].map(|k| mix(mix(l, p[k], 0.75), 1.0, 0.12)));
                    // Тело стекла, светлая кромка и блик сверху с выгнутым краем, как в Aero.
                    let rim = smooth(0.98, 0.55, soft[i]);
                    let gloss = smooth(0.012, -0.012, y - (0.47 - 0.22 * x * x)) * mix(0.42, 0.16, y / 0.47);
                    let glow = smooth(0.7, 1.0, y) * 0.14;
                    let w = (rim * 0.85).max(gloss + glow).clamp(0.0, 1.0);
                    let body = 0.36 + 0.12 * (1.0 - l);
                    let al = body + (1.0 - body) * w;
                    // Белое поверх полупрозрачного тела.
                    let m = w / al;
                    [mix(c[0], 1.0, m), mix(c[1], 1.0, m), mix(c[2], 1.0, m), al * p[3]]
                })
                .collect()
        }
        "outline" => {
            thin = true;
            let c = flat([1.0; 3]);
            lines(&inset(&src, 236), 3.0).into_iter().map(|v| [c[0], c[1], c[2], v]).collect()
        }
        "silhouette" => {
            let (lo, hi) = levels(&src);
            let c = flat([1.0; 3]);
            src.iter()
                .map(|p| {
                    let k = if hi - lo < 0.08 { 1.0 } else { smooth(0.0, 1.0, (lum(p) - lo) / (hi - lo)) };
                    [c[0], c[1], c[2], p[3] * mix(0.26, 1.0, k)]
                })
                .collect()
        }
        "neon" => {
            thin = true;
            let s = inset(&src, 216);
            let ln = lines(&s, 2.6);
            let (near, far) = (blur1(&ln, 4), blur1(&ln, 11));
            let c = flat([1.0; 3]);
            (0..N * N)
                .map(|i| {
                    let glow = (near[i] * 0.9 + far[i] * 1.1).min(0.85);
                    let core = ln[i];
                    // Тёмная подложка внутри значка: неон читается и на светлом фоне.
                    let back = s[i][3] * 0.38;
                    let al = 1.0 - (1.0 - core) * (1.0 - glow) * (1.0 - back);
                    if al <= 0.0 {
                        return [0.0; 4];
                    }
                    let lit = (1.0 - (1.0 - core) * (1.0 - glow)) / al;
                    let v = [0, 1, 2].map(|k| mix(c[k], 1.0, core * 0.6) * lit);
                    [v[0], v[1], v[2], al]
                })
                .collect()
        }
        "pixel" => {
            pixel = true;
            resample(&src, N, GRID)
                .iter()
                .map(|p| {
                    if p[3] < 0.45 {
                        return [0.0; 4];
                    }
                    let c = toned([0, 1, 2].map(|k| (p[k] * 5.0).round() / 5.0));
                    [c[0], c[1], c[2], 1.0]
                })
                .collect()
        }
        _ => src
            .iter()
            .map(|p| {
                let c = toned([p[0], p[1], p[2]]);
                [c[0], c[1], c[2], p[3]]
            })
            .collect(),
    };
    for p in px.iter_mut() {
        p[3] *= cfg.alpha.clamp(0.05, 1.0);
    }
    Styled { px, thin, pixel }
}

fn sized(s: &Styled, n: usize) -> Vec<u8> {
    if s.pixel {
        if n >= GRID * 2 {
            // Ровные квадраты: целый множитель, остаток — пустые поля.
            let k = n / GRID;
            let o = (n - k * GRID) / 2;
            let mut out = vec![[0.0; 4]; n * n];
            for y in 0..k * GRID {
                for x in 0..k * GRID {
                    out[(y + o) * n + x + o] = s.px[y / k * GRID + x / k];
                }
            }
            return to_u8(&out);
        }
        return to_u8(&resample(&s.px, GRID, n));
    }
    let mut v = resample(&s.px, N, n);
    if s.thin && n <= 64 {
        let cap = s.px.iter().fold(0.0f32, |m, p| m.max(p[3]));
        let k = if n <= 32 { 1.9 } else { 1.35 };
        for p in v.iter_mut() {
            p[3] = (p[3] * k).min(cap);
        }
    }
    to_u8(&v)
}

/// Готовая картинка n×n для предпросмотра.
pub fn preview(master: &[u8], cfg: &Cfg, n: usize) -> Vec<u8> {
    sized(&style(master, cfg), n)
}

/// Готовый файл .ico со всеми размерами, которые просит Проводник.
pub fn ico(master: &[u8], cfg: &Cfg) -> Vec<u8> {
    let st = style(master, cfg);
    let imgs: Vec<Vec<u8>> = SIZES
        .iter()
        .map(|&n| {
            let p = sized(&st, n);
            if n == 256 { png(&p, n) } else { dib(&p, n) }
        })
        .collect();
    let mut out = vec![0, 0, 1, 0, SIZES.len() as u8, 0];
    let mut off = 6 + 16 * SIZES.len();
    for (n, d) in SIZES.iter().zip(&imgs) {
        out.extend([*n as u8, *n as u8, 0, 0, 1, 0, 32, 0]); // 256 записывается как 0
        out.extend((d.len() as u32).to_le_bytes());
        out.extend((off as u32).to_le_bytes());
        off += d.len();
    }
    imgs.iter().for_each(|d| out.extend(d));
    out
}

fn dib(p: &[u8], n: usize) -> Vec<u8> {
    let mut o = vec![];
    o.extend(40u32.to_le_bytes());
    o.extend((n as i32).to_le_bytes());
    o.extend((2 * n as i32).to_le_bytes());
    o.extend([1, 0, 32, 0]);
    o.extend([0u8; 24]);
    for y in (0..n).rev() {
        for x in 0..n {
            let q = &p[(y * n + x) * 4..];
            o.extend([q[2], q[1], q[0], q[3]]);
        }
    }
    let stride = n.div_ceil(32) * 4;
    for y in (0..n).rev() {
        let mut row = vec![0u8; stride];
        for x in 0..n {
            if p[(y * n + x) * 4 + 3] == 0 {
                row[x / 8] |= 0x80 >> (x % 8);
            }
        }
        o.extend(row);
    }
    o
}

pub fn png(p: &[u8], n: usize) -> Vec<u8> {
    let mut out = vec![];
    {
        let mut e = png::Encoder::new(&mut out, n as u32, n as u32);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        let mut w = e.write_header().expect("png");
        w.write_image_data(p).expect("png");
    }
    out
}

/// Читает PNG, который мы сами и сохранили (RGBA, 256×256).
pub fn unpng(b: &[u8]) -> Option<Vec<u8>> {
    let mut r = png::Decoder::new(std::io::Cursor::new(b)).read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()?];
    let i = r.next_frame(&mut buf).ok()?;
    (i.color_type == png::ColorType::Rgba && i.width as usize == N && i.height as usize == N).then_some(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disc() -> Vec<u8> {
        (0..N * N)
            .flat_map(|i| {
                let (x, y) = ((i % N) as f32 - 128.0, (i / N) as f32 - 128.0);
                let r = (x * x + y * y).sqrt();
                if r < 50.0 { [250, 220, 40, 255] } else if r < 110.0 { [200, 30, 30, 255] } else { [0; 4] }
            })
            .collect()
    }
    fn cfg(p: &str) -> Cfg {
        Cfg { preset: p.into(), ..Default::default() }
    }
    fn at(v: &[u8], x: usize, y: usize) -> [u8; 4] {
        v[(y * N + x) * 4..][..4].try_into().unwrap()
    }

    #[test]
    fn untouched_original() {
        let d = disc();
        assert_eq!(preview(&d, &cfg("orig"), N), d);
    }

    #[test]
    fn bw_is_grey_and_outline_is_hollow() {
        let d = disc();
        let b = preview(&d, &cfg("bw"), N);
        assert!(b.chunks(4).all(|p| p[0] == p[1] && p[1] == p[2]));
        let o = preview(&d, &cfg("outline"), N);
        assert_eq!(at(&o, 128, 128)[3], 0, "внутри нет заливки");
        assert!(o.chunks(4).filter(|p| p[3] > 0).all(|p| p[..3] == [255; 3]), "линия белая");
        // Внешняя граница и граница внутреннего круга.
        let hits = (128..N).filter(|&x| at(&o, x, 128)[3] == 255 && at(&o, x - 1, 128)[3] < 255).count();
        assert_eq!(hits, 2);
    }

    #[test]
    fn alpha_and_tint() {
        let d = disc();
        let mut c = cfg("outline");
        c.alpha = 0.5;
        c.tint = 1.0;
        c.hue = 0.0;
        let o = preview(&d, &c, N);
        let m = o.chunks(4).max_by_key(|p| p[3]).unwrap();
        assert!((126..=129).contains(&m[3]) && m[0] > m[1] + 60);
        let g = preview(&d, &cfg("glass"), N);
        assert!((60..200).contains(&at(&g, 128, 200)[3]), "стекло просвечивает");
    }

    #[test]
    fn ico_layout() {
        for p in ["orig", "bw", "glass", "outline", "silhouette", "neon", "duo", "pixel"] {
            let f = ico(&disc(), &cfg(p));
            let mut end = 0;
            for i in 0..f[4] as usize {
                let e = &f[6 + i * 16..];
                let len = u32::from_le_bytes(e[8..12].try_into().unwrap()) as usize;
                end = u32::from_le_bytes(e[12..16].try_into().unwrap()) as usize + len;
            }
            assert_eq!(end, f.len());
        }
        let d = disc();
        assert_eq!(unpng(&png(&d, N)).unwrap(), d);
    }
}

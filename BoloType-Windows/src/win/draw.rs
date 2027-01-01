//! Draws the bubble in software: an anti-aliased disc with a mic, stop or spinner glyph, a voice ring and a language
//! badge. Pixels are premultiplied BGRA, as UpdateLayeredWindow wants them.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Face {
    Loading,
    Idle,
    Recording,
    Finishing,
}

pub struct Look {
    pub face: Face,
    /// 0..1, how loud the voice is now.
    pub level: f32,
    /// Spinner angle (radians).
    pub spin: f32,
    /// Recent voice levels (0..1), oldest first: the waveform while recording.
    pub wave: Vec<f32>,
}

/// A text mask: coverage 0..255, `w` x `h`.
pub struct Mask {
    pub w: usize,
    pub h: usize,
    pub a: Vec<u8>,
}

#[derive(Clone, Copy)]
struct C {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

fn rgb(hex: u32, a: f32) -> C {
    C { r: ((hex >> 16) & 255) as f32 / 255.0, g: ((hex >> 8) & 255) as f32 / 255.0, b: (hex & 255) as f32 / 255.0, a }
}

fn lerp(a: C, b: C, t: f32) -> C {
    C { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t, a: a.a + (b.a - a.a) * t }
}

/// Premultiplied "over".
fn over(dst: &mut [f32; 4], c: C, cov: f32) {
    let a = (c.a * cov).clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    dst[0] = c.r * a + dst[0] * (1.0 - a);
    dst[1] = c.g * a + dst[1] * (1.0 - a);
    dst[2] = c.b * a + dst[2] * (1.0 - a);
    dst[3] = a + dst[3] * (1.0 - a);
}

fn cov(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

fn len(x: f32, y: f32) -> f32 {
    (x * x + y * y).sqrt()
}

fn seg(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32, r: f32) -> f32 {
    let (vx, vy) = (bx - ax, by - ay);
    let t = (((px - ax) * vx + (py - ay) * vy) / (vx * vx + vy * vy).max(1e-6)).clamp(0.0, 1.0);
    len(px - ax - vx * t, py - ay - vy * t) - r
}

/// The mic glyph, in units of the disc radius.
fn mic(x: f32, y: f32) -> f32 {
    let body = seg(x, y, 0.0, -0.34, 0.0, -0.04, 0.15);
    let ring = (len(x, y + 0.10) - 0.31).abs() - 0.062;
    let holder = ring.max(-0.10 - y);
    let stem = seg(x, y, 0.0, 0.22, 0.0, 0.36, 0.062);
    let base = seg(x, y, -0.15, 0.38, 0.15, 0.38, 0.062);
    body.min(holder).min(stem).min(base)
}

#[allow(dead_code)]
fn stop(x: f32, y: f32) -> f32 {
    let (b, rc) = (0.25f32, 0.07f32);
    let qx = x.abs() - b + rc;
    let qy = y.abs() - b + rc;
    len(qx.max(0.0), qy.max(0.0)) + qx.max(qy).min(0.0) - rc
}

/// A row of rounded bars that rise with the voice and sink to dots in silence, newest on the right.
fn wave(x: f32, y: f32, levels: &[f32]) -> f32 {
    let n = levels.len().max(1);
    let gap = 0.86 / n as f32;
    let i = (((x + 0.43) / gap).floor() as isize).clamp(0, n as isize - 1) as usize;
    let bx = -0.43 + gap * (i as f32 + 0.5);
    let v = levels.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0);
    let h = 0.02 + 0.40 * v;
    seg(x, y, bx, -h, bx, h, gap * 0.30)
}

fn spinner(x: f32, y: f32, spin: f32) -> f32 {
    let ring = (len(x, y) - 0.36).abs() - 0.065;
    let mut a = y.atan2(x) - spin;
    let tau = std::f32::consts::TAU;
    a = a.rem_euclid(tau);
    if a < tau * 0.72 { ring } else { ring.max(0.08) }
}

/// Size of the bubble window for a DPI scale.
pub fn size(scale: f32) -> usize {
    (86.0 * scale).round() as usize
}

/// Renders the bubble, `n` x `n` px. `badge`: the language text mask, drawn in a pill at the lower right.
pub fn render(n: usize, scale: f32, look: &Look, badge: Option<&Mask>) -> Vec<u32> {
    let r = 26.0 * scale;
    let cx = n as f32 / 2.0;
    let cy = n as f32 / 2.0 - 2.0 * scale;
    let (top, bottom) = match look.face {
        Face::Loading => (rgb(0xA1A1AA, 1.0), rgb(0x71717A, 1.0)),
        Face::Idle | Face::Finishing => (rgb(0x8B5CF6, 1.0), rgb(0x6D28D9, 1.0)),
        Face::Recording => (rgb(0xFF6B6B, 1.0), rgb(0xE53935, 1.0)),
    };
    let white = rgb(0xFFFFFF, 1.0);
    let ring_r = r + (3.0 + 11.0 * look.level.clamp(0.0, 1.0)) * scale;
    // Badge pill geometry.
    let (bw, bh) = badge.map(|m| (m.w as f32 + 10.0 * scale, m.h as f32 + 4.0 * scale)).unwrap_or((0.0, 0.0));
    let bx1 = (cx + r * 1.02).min(n as f32 - 1.0);
    let bx0 = bx1 - bw;
    let by0 = cy + r * 0.52;
    let mut out = vec![0u32; n * n];
    for py in 0..n {
        for px in 0..n {
            let x = px as f32 + 0.5 - cx;
            let y = py as f32 + 0.5 - cy;
            let d = len(x, y);
            let mut p = [0f32; 4];
            // Soft shadow.
            let sd = len(x, y - 2.0 * scale) - r;
            let sh = (1.0 - (sd + 1.0) / (5.0 * scale)).clamp(0.0, 1.0);
            over(&mut p, rgb(0x000000, 0.32), sh * sh);
            // Voice ring.
            if look.face == Face::Recording {
                over(&mut p, rgb(0xFF5A5F, 0.30), cov(d - ring_r));
            }
            // Disc with a vertical gradient.
            let t = ((y + r) / (2.0 * r)).clamp(0.0, 1.0);
            over(&mut p, lerp(top, bottom, t), cov(d - r));
            // Thin light rim.
            over(&mut p, rgb(0xFFFFFF, 0.18), cov((d - r + 0.8 * scale).abs() - 0.6 * scale));
            // Glyph.
            let (ux, uy) = (x / r, y / r);
            let g = match look.face {
                Face::Idle => mic(ux, uy),
                Face::Recording => wave(ux, uy, &look.wave),
                Face::Loading | Face::Finishing => spinner(ux, uy, look.spin),
            };
            over(&mut p, white, cov(g * r));
            // Language badge.
            if let Some(m) = badge {
                let fx = px as f32 + 0.5;
                let fy = py as f32 + 0.5;
                let hr = bh / 2.0;
                let ccx = fx.clamp(bx0 + hr, bx1 - hr);
                let pd = len(fx - ccx, fy - (by0 + hr)) - hr;
                over(&mut p, rgb(0x1E1B2E, 0.94), cov(pd));
                over(&mut p, rgb(0xFFFFFF, 0.35), cov(pd.abs() - 0.5 * scale));
                let mx = px as isize - (bx0 + 5.0 * scale).round() as isize;
                let my = py as isize - (by0 + 2.0 * scale).round() as isize;
                if mx >= 0 && my >= 0 && (mx as usize) < m.w && (my as usize) < m.h {
                    let a = m.a[my as usize * m.w + mx as usize] as f32 / 255.0;
                    over(&mut p, white, a);
                }
            }
            let to = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
            out[py * n + px] = (to(p[3]) << 24) | (to(p[0]) << 16) | (to(p[1]) << 8) | to(p[2]);
        }
    }
    out
}

/// Straight (not premultiplied) BGRA, for icons.
pub fn unpremultiply(px: &mut [u32]) {
    for v in px.iter_mut() {
        let a = (*v >> 24) & 255;
        if a == 0 || a == 255 {
            continue;
        }
        let f = |c: u32| ((c * 255 + a / 2) / a).min(255);
        *v = (a << 24) | (f((*v >> 16) & 255) << 16) | (f((*v >> 8) & 255) << 8) | f(*v & 255);
    }
}

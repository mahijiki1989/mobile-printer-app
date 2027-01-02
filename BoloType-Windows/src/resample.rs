//! Streaming resampler to 16 kHz (windowed sinc, table driven), for microphones at 44.1 / 48 kHz or any rate.

pub struct Resampler {
    /// Input samples per output sample.
    step: f64,
    /// Filter half-width, in input samples.
    half: usize,
    table: Vec<f32>,
    /// Table entries per input sample of distance.
    res: usize,
    cutoff: f64,
    buf: Vec<f32>,
    /// Position of the next output, in input samples from buf[0].
    pos: f64,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Resampler {
        let step = from as f64 / to as f64;
        let cutoff = (1.0 / step).min(1.0) * 0.95;
        let half = (12.0 / cutoff).ceil() as usize;
        let res = 256;
        let n = half * res + 1;
        let mut table = vec![0f32; n];
        for (i, t) in table.iter_mut().enumerate() {
            let d = i as f64 / res as f64;
            let x = d * cutoff;
            let sinc = if x.abs() < 1e-9 { 1.0 } else { (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) };
            let win = 0.5 + 0.5 * (std::f64::consts::PI * d / half as f64).cos();
            *t = (sinc * win * cutoff) as f32;
        }
        // Start with silence as history, so the first output is centered on the first input.
        Resampler { step, half, table, res, cutoff, buf: vec![0.0; half], pos: half as f64 }
    }

    pub fn passthrough(&self) -> bool {
        (self.step - 1.0).abs() < 1e-9
    }

    fn k(&self, d: f64) -> f32 {
        let a = d.abs() * self.res as f64;
        let i = a as usize;
        if i + 1 >= self.table.len() {
            return 0.0;
        }
        let f = (a - i as f64) as f32;
        self.table[i] * (1.0 - f) + self.table[i + 1] * f
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.passthrough() {
            out.extend_from_slice(input);
            return;
        }
        let _ = self.cutoff;
        self.buf.extend_from_slice(input);
        let h = self.half as isize;
        while self.pos + (self.half as f64) < self.buf.len() as f64 {
            let c = self.pos.floor() as isize;
            let frac = self.pos - c as f64;
            let mut acc = 0f32;
            let mut norm = 0f32;
            for j in (-h + 1)..=h {
                let idx = c + j;
                if idx < 0 {
                    continue;
                }
                let w = self.k(j as f64 - frac);
                acc += self.buf[idx as usize] * w;
                norm += w;
            }
            out.push(if norm.abs() > 1e-6 { acc / norm } else { 0.0 });
            self.pos += self.step;
        }
        // Keep `half` samples of history before the next position.
        let keep_from = (self.pos.floor() as usize).saturating_sub(self.half);
        if keep_from > 0 {
            self.buf.drain(..keep_from);
            self.pos -= keep_from as f64;
        }
    }
}

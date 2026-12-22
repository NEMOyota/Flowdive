//! WebRTC AEC3 with a render-correlated residual gate ahead of BOTH network paths.
//! This pipeline contains single-threaded graph state. Run it on the audio worker.
use aec3::{
    nodes::audio::AudioFormat,
    pipelines::linear::{self, LinearPipeline},
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
#[derive(Default, Debug, PartialEq, Eq, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scene {
    #[default]
    Auto,
    Headset,
    Speaker,
}
impl Scene {
    pub fn resolve(self, device: &str) -> Self {
        if self != Self::Auto {
            return self;
        }
        let d = device.to_lowercase();
        if ["headphones", "headset", "耳机", "耳麦", "airpods"]
            .iter()
            .any(|s| d.contains(s))
        {
            Self::Headset
        } else {
            Self::Speaker
        }
    }
}
#[derive(Clone, Copy, Default, Serialize)]
pub struct Diagnostics {
    pub scene: Scene,
    pub aec: bool,
    pub reference: bool,
    pub suppressed: bool,
    pub double_talk: bool,
    pub delay_ms: u32,
}
pub const N: usize = 320;
const HISTORY: usize = 16 * 320 + N;
type Block = [i16; N];
/// 16 kHz reference FIFO. Smooth one sample of clock skew per quantum.
/// An underrun is never filled with old audio.
#[derive(Default)]
pub struct Reference {
    queue: VecDeque<i16>,
    primed: bool,
}
impl Reference {
    pub fn push(&mut self, s: i16) {
        if self.queue.len() >= N * 6 {
            self.queue.pop_front();
        }
        self.queue.push_back(s)
    }
    pub fn take(&mut self) -> Block {
        let mut out = [0; N];
        let len = self.queue.len();
        if !self.primed && len < N + 80 {
            return out;
        }
        self.primed = true;
        if len < N - 1 {
            self.primed = false;
            self.queue.clear();
            return out;
        }
        let k = if len > N + 400 {
            N + 1
        } else if len < N + 40 {
            N - 1
        } else {
            N
        };
        for (i, s) in out.iter_mut().enumerate() {
            *s = self.queue[((i * k + N / 2) / N).min(k - 1)];
        }
        self.queue.drain(..k);
        out
    }
}
pub struct Echo {
    aec: LinearPipeline,
    history: Vec<f32>,
    tail: u8,
    lag: usize,
    attenuation: f32,
    locked: bool,
    independent: u8,
    since_far: u32,
}
pub struct Clean {
    pub samples: Block,
    pub info: Diagnostics,
}
fn energy(x: &[f32]) -> f32 {
    x.iter().map(|n| n * n).sum::<f32>()
}
impl Echo {
    pub fn new() -> Result<Self, &'static str> {
        let f = AudioFormat::ten_ms(16000, 1);
        let aec = linear::builder(f, f)
            .initial_delay_ms(70)
            .enable_noise_suppression(false)
            .enable_gain_controller2(false)
            .build()
            .map_err(|_| "回声消除初始化失败")?;
        Ok(Self {
            aec,
            history: vec![0.; HISTORY],
            tail: 0,
            lag: 0,
            attenuation: 0.35,
            locked: false,
            independent: 0,
            since_far: 0,
        })
    }
    fn align(&self, mic: &[f32]) -> (usize, f32, f32) {
        let count = self.history.len() - N;
        let mut best = (self.lag, 0.0, 0.0);
        let score = |lag: usize, stride: usize| {
            let r = &self.history[count - lag..count - lag + N];
            let (mut dot, mut x, mut y) = (0f32, 1e-9f32, 1e-9f32);
            for i in (0..N).step_by(stride) {
                dot += r[i] * mic[i];
                x += r[i] * r[i];
                y += mic[i] * mic[i];
            }
            (lag, dot.abs() / (x * y).sqrt(), dot / x)
        };
        // Scan all integer lags at sparse sample positions, then refine around the
        // best candidate and the previous lock. No assumption of frame-aligned delay.
        for lag in 0..=count {
            let v = score(lag, 8);
            if v.1 > best.1 {
                best = v
            }
        }
        let rough = best.0;
        best.1 = 0.;
        for mid in [rough, self.lag] {
            for lag in mid.saturating_sub(4)..=(mid + 4).min(count) {
                let v = score(lag, 1);
                if v.1 > best.1 {
                    best = v
                }
            }
        }
        best
    }
    pub fn process(&mut self, render: &Block, captured: &Block) -> Result<Clean, &'static str> {
        let r = render.map(|x| x as f32 / 32768.);
        let m = captured.map(|x| x as f32 / 32768.);
        let mut out = [0f32; N];
        self.history.copy_within(N.., 0);
        self.history[HISTORY - N..].copy_from_slice(&r);
        if energy(&r) > 0.00015 {
            self.tail = 23;
            self.since_far += 1
        } else {
            self.tail = self.tail.saturating_sub(1)
        }
        for i in [0, 160] {
            self.aec
                .handle_render_frame(&r[i..i + 160])
                .map_err(|_| "播放参考流错误")?;
            if !self
                .aec
                .process_capture_frame(&m[i..i + 160], &mut out[i..i + 160])
                .map_err(|_| "AEC 处理失败")?
            {
                out[i..i + 160].fill(0.)
            }
        }
        let mut info = Diagnostics {
            scene: Scene::Speaker,
            aec: true,
            reference: self.tail > 0,
            ..Default::default()
        };
        if self.tail == 0 {
            self.since_far = 0;
            self.independent = 0;
            return Ok(Clean {
                samples: *captured,
                info,
            });
        }
        let mic_rms = (energy(&m) / N as f32).sqrt();
        let (lag, corr, gain) = if mic_rms > 0.001 {
            self.align(&m)
        } else {
            (self.lag, 0., 0.)
        };
        let prev = &self.history[HISTORY - N - self.lag..];
        let prev_level = (energy(&prev[..N]) / N as f32).sqrt() * self.attenuation;
        // Do not relock onto accidental harmonic matches during near-end speech.
        // During double talk a periodic near-end vowel can correlate with a
        // different render delay on every block. Test the locked path before
        // accepting such a jump, otherwise the user's speech gets truncated.
        let prev_dot = m.iter().zip(prev).map(|(a, b)| a * b).sum::<f32>();
        let coherence = prev_dot.abs() / (energy(&prev[..N]) * energy(&m) + 1e-10).sqrt();
        let hold = self.independent >= 2
            && self.locked
            && lag.abs_diff(self.lag) > 128
            && coherence < 0.78
            && mic_rms > prev_level + 0.009
            && corr < 0.95;
        let surge = hold || (self.locked && mic_rms > prev_level * 1.5 + 0.018 && corr < 0.93);
        if !surge && corr > 0.70 && gain.abs() < 3.0 {
            if !self.locked || lag.abs_diff(self.lag) > 128 {
                self.aec
                    .set_delay_ms((lag / 16) as i32)
                    .map_err(|_| "AEC 延迟对齐失败")?;
            }
            self.lag = lag;
            self.locked = true;
            if corr > 0.85 {
                self.attenuation = gain.abs().clamp(0.02, 2.5)
            }
        }
        info.delay_ms = (self.lag / 16) as u32;
        let start = HISTORY - N - self.lag;
        let aligned = &self.history[start..start + N];
        let expected = (energy(aligned) / N as f32).sqrt() * self.attenuation;
        let residual = (energy(&out) / N as f32).sqrt();
        let independent = surge
            || mic_rms > 0.009
                && corr < 0.76
                && (mic_rms > expected * 1.18 + 0.004
                    || (self.locked && mic_rms > expected && corr < 0.52)
                    || residual > 0.012 && residual > mic_rms * 0.45);
        self.independent = if independent {
            self.independent.saturating_add(1)
        } else {
            0
        };
        info.double_talk = self.independent >= 2 && (self.locked || self.since_far > 5);
        if !info.double_talk {
            info.suppressed = true;
            return Ok(Clean {
                samples: [0; N],
                info,
            });
        }
        // During a genuine interruption the adaptive suppressor can attenuate the
        // onset. Recover only the component orthogonal to the aligned render.
        if residual < 0.008 {
            let proj =
                m.iter().zip(aligned).map(|(a, b)| a * b).sum::<f32>() / (energy(aligned) + 1e-7);
            for j in 0..N {
                out[j] = m[j] - proj * aligned[j];
            }
        }
        Ok(Clean {
            samples: out.map(|x| (x.clamp(-1., 1.) * 32767.) as i16),
            info,
        })
    }
}

/// A barge-in stops playback immediately. A separate, stricter decision gates
/// transcription. A short burst confined to the measured echo path can stop
/// speech but cannot start a desktop command.
#[derive(Default)]
pub struct NearEnd {
    remaining: u32,
    independent: u8,
    overlap: bool,
}
impl NearEnd {
    pub fn start(&mut self, d: Diagnostics) {
        self.overlap = d.aec && d.reference;
        self.remaining = if self.overlap {
            (if d.delay_ms == 0 { 320 } else { d.delay_ms }) + 20
        } else {
            0
        };
        self.independent = 0;
    }
    pub fn feed(&mut self, d: Diagnostics, x: &Block) {
        if self.remaining > 0 {
            self.remaining = self.remaining.saturating_sub(20);
            return;
        }
        if !d.suppressed
            && (!d.reference || d.double_talk)
            && x.iter().map(|&v| i64::from(v).pow(2)).sum::<i64>() > (N as i64) * 230 * 230
        {
            self.independent = self.independent.saturating_add(1)
        }
    }
    pub fn allow(&self) -> bool {
        !self.overlap || self.independent >= 3
    }
}

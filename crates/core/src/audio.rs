//! A detector runs on native 20 ms blocks before speech recognition.
use std::collections::VecDeque;
pub const MAX_SAMPLES: usize = 16000 * 20;
#[derive(Default)]
pub struct Vad {
    noise: f32,
    loud: u8,
    quiet: u8,
    active: bool,
    over_limit: bool,
    pre: VecDeque<i16>,
    speech: Vec<i16>,
}
pub enum Edge {
    Start,
    End(Vec<i16>),
    Discarded,
    None,
}
impl Vad {
    pub fn feed(&mut self, frame: &[i16; 320]) -> Edge {
        let rms = (frame.iter().map(|&s| (s as f32).powi(2)).sum::<f32>() / 320.).sqrt();
        let hot = rms > (self.noise * 3.0).clamp(180., 900.);
        if !hot && !self.active {
            self.noise = self.noise * 0.96 + rms * 0.04
        }
        self.loud = if hot { self.loud.saturating_add(1) } else { 0 };
        if !self.active {
            self.pre.extend(frame);
            while self.pre.len() > 3840 {
                self.pre.pop_front();
            }
            if self.loud >= 2 {
                self.active = true;
                self.speech.extend(self.pre.drain(..));
                self.quiet = 0;
                return Edge::Start;
            }
        } else {
            // A truncation could turn one long sentence into two unrelated
            // commands. Hold the freeze until a real pause and discard it all.
            if !self.over_limit {
                if self.speech.len() + frame.len() > MAX_SAMPLES {
                    self.over_limit = true;
                    self.speech.fill(0);
                    self.speech.clear();
                } else {
                    self.speech.extend(frame);
                }
            }
            self.quiet = if hot { 0 } else { self.quiet.saturating_add(1) };
            if self.quiet >= 20 {
                self.active = false;
                self.loud = 0;
                if std::mem::take(&mut self.over_limit) {
                    return Edge::Discarded;
                }
                return Edge::End(std::mem::take(&mut self.speech));
            }
        }
        Edge::None
    }
}
// IMA ADPCM, high nibble first, reset predictor and index per utterance (audioop).
pub fn ima(samples: &[i16]) -> Option<Vec<u8>> {
    if samples.is_empty() || samples.len() > MAX_SAMPLES || !samples.len().is_multiple_of(320) {
        return None;
    }
    const STEP: [i32; 89] = [
        7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60,
        66, 73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371,
        408, 449, 494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878,
        2066, 2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845,
        8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086,
        29794, 32767,
    ];
    let (mut index, mut pred) = (0i32, 0i32);
    let mut nibble = |s: i16| {
        let step = STEP[index as usize];
        let delta = i32::from(s) - pred;
        let mut left = delta.abs();
        let mut code = 0;
        let mut adjust = step >> 3;
        for shift in 0..3 {
            let part = step >> shift;
            if left >= part {
                code |= 4 >> shift;
                left -= part;
                adjust += part;
            }
        }
        index = (index + [-1, -1, -1, -1, 2, 4, 6, 8][code]).clamp(0, 88);
        pred = (pred + if delta < 0 { -adjust } else { adjust }).clamp(-32768, 32767);
        code as u8 | if delta < 0 { 8 } else { 0 }
    };
    Some(
        samples
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| nibble(p[0]) << 4 | nibble(p[1]))
            .collect(),
    )
}

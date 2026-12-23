//! The voice session outlives individual capture sources and audio settings.
use crate::echo::Scene;
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{mpsc, watch};

pub const DEPTH: usize = 8;
pub const LEGACY_CTX: u64 = 8192;
/// Leave a quarter of the window for a long turn, pending ASR and TTS.
pub fn rollover_at(capacity: u64) -> u64 {
    if capacity == LEGACY_CTX {
        6200
    } else {
        capacity / 4 * 3
    }
}
pub const ROLL: &str = "上下文高水位";
pub type Playback = Arc<Mutex<VecDeque<f32>>>;
pub struct Chunk {
    pub pcm: Vec<i16>,
    pub utterance: u64,
    pub listen: bool,
    pub epoch: u64,
    pub generation: u64,
}
#[derive(Default, Clone, Serialize)]
pub struct Metrics {
    pub session_id: String,
    pub connected: bool,
    pub kv_cache_length: Option<u64>,
    pub vision_tokens: Option<u64>,
    pub vision_slices: Option<u64>,
    pub audio_queued: usize,
    pub audio_dropped_chunks: u64,
    pub reconnects: u64,
    pub last_reconnect_reason: String,
}
impl Metrics {
    pub fn read(&mut self, event: &Value) {
        match event["type"].as_str() {
            Some("session.created") => {
                self.session_id = event["session_id"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                    .take(64)
                    .collect();
                self.connected = true;
                self.kv_cache_length = None;
                self.vision_tokens = None;
                self.vision_slices = None;
            }
            Some("response.output.delta" | "response.done") => {}
            _ => return,
        }
        let m = &event["metrics"];
        if let Some(n) = m["kv_cache_length"].as_u64() {
            self.kv_cache_length = Some(n);
        }
        if let Some(n) = m["vision_tokens"].as_u64().filter(|n| *n > 0) {
            self.vision_tokens = Some(n);
        }
        if let Some(n) = m["vision_slices"].as_u64().filter(|n| *n > 0) {
            self.vision_slices = Some(n);
        }
    }
    pub fn reconnect(&mut self, reason: &str) {
        self.connected = false;
        self.reconnects += 1;
        self.last_reconnect_reason = reason.into();
    }
}
pub fn retry_delay(failures: u32) -> Duration {
    Duration::from_millis(500u64 << failures.min(5))
}
pub struct Voice {
    pub metrics: Metrics,
    pub play: Playback,
    pub scene: watch::Sender<Scene>,
    pub speaking: bool,
    pub responding: bool,
    pub pending_asr: usize,
    pub output_epoch: u64,
    pub generation: u64,
    pub muted: bool,
    pub mic: bool,
    tx: Option<mpsc::Sender<Chunk>>,
}
impl Default for Voice {
    fn default() -> Self {
        Self {
            metrics: Default::default(),
            play: Default::default(),
            scene: watch::channel(Scene::Auto).0,
            speaking: false,
            responding: false,
            pending_asr: 0,
            output_epoch: 0,
            generation: 0,
            muted: false,
            mic: false,
            tx: None,
        }
    }
}
impl Voice {
    pub fn configure(&mut self, replies: bool, scene: Scene) {
        self.scene.send_if_modified(|old| {
            let change = *old != scene;
            *old = scene;
            change
        });
        if self.muted == replies {
            self.muted = !replies;
            self.output_epoch += 1;
            if self.muted {
                self.responding = false;
                self.silence();
            }
        }
    }
    pub fn silence(&self) {
        self.play.lock().unwrap().clear()
    }
    fn set_mic(&mut self, on: bool) {
        if self.mic != on {
            self.generation += 1;
            self.mic = on;
            self.speaking = false;
            self.responding = false;
            self.pending_asr = 0;
            self.silence();
        }
    }
    /// Recognition-only has no companion sender, pending playback or queue.
    /// Muting a duplex session is a separate action that keeps its connection.
    pub fn recognition_only(&mut self, on: bool) {
        self.set_mic(on);
        self.tx = None;
        self.metrics = Metrics::default();
        self.configure(false, Scene::Auto);
        self.silence();
    }
    // Dropping the microphone does not drop the sender or create another WebSocket.
    pub fn microphone(&mut self, on: bool) -> Option<mpsc::Receiver<Chunk>> {
        self.set_mic(on);
        if on && self.tx.as_ref().is_none_or(mpsc::Sender::is_closed) {
            let (tx, rx) = mpsc::channel(DEPTH);
            self.tx = Some(tx);
            return Some(rx);
        }
        None
    }
    pub fn queue(&mut self, pcm: Vec<i16>, utterance: u64, listen: bool) -> bool {
        let Some(tx) = &self.tx else { return false };
        // Reject the NEW chunk on overrun. The audio callback and local VAD never await a network write.
        if tx
            .try_send(Chunk {
                pcm,
                utterance,
                listen: listen || self.muted,
                epoch: self.output_epoch,
                generation: self.generation,
            })
            .is_err()
        {
            self.metrics.audio_dropped_chunks += 1;
            return false;
        }
        true
    }
    pub fn diagnostics(&self) -> Metrics {
        let mut m = self.metrics.clone();
        m.audio_queued = self.tx.as_ref().map_or(0, |tx| DEPTH - tx.capacity());
        m
    }
    pub fn idle_rollover(&self, server_idle: bool, capacity: u64) -> bool {
        self.mic
            && !self.speaking
            && !self.responding
            && self.pending_asr == 0
            && server_idle
            && self
                .metrics
                .kv_cache_length
                .is_some_and(|n| n >= rollover_at(capacity))
            && self.play.lock().unwrap().is_empty()
            && self.tx.as_ref().is_some_and(|tx| tx.capacity() == DEPTH)
    }
}

#[derive(Default)]
pub struct VisualCadence {
    last: Option<(u64, u64, Vec<u8>)>,
}
impl VisualCadence {
    pub fn due(&self, ms: u64, revision: u64, key: &[u8], ask: bool) -> bool {
        let Some((last, rev, prev)) = &self.last else {
            return true;
        };
        let elapsed = ms.saturating_sub(*last);
        if elapsed < 1000 {
            return false;
        }
        if ask || revision != *rev || prev.len() != key.len() {
            return true;
        }
        let changed = prev
            .iter()
            .zip(key)
            .filter(|(a, b)| a.abs_diff(**b) > 1)
            .count();
        let interval = if changed * 100 > key.len() * 40 {
            1000
        } else if changed * 200 > key.len() {
            4000
        } else {
            9000
        };
        elapsed >= interval
    }
    pub fn sent(&mut self, ms: u64, revision: u64, key: Vec<u8>) {
        self.last = Some((ms, revision, key))
    }
}
pub fn jpeg(
    rgb: &[u8],
    (w, h): (usize, usize),
    bounds: (usize, usize),
    quality: u8,
) -> Option<Vec<u8>> {
    if w == 0 || h == 0 || w.checked_mul(h)?.checked_mul(3)? != rgb.len() {
        return None;
    }
    let ratio = (bounds.0 as f64 / w as f64)
        .min(bounds.1 as f64 / h as f64)
        .min(1.);
    let sw = ((w as f64 * ratio).round() as usize).max(1);
    let sh = ((h as f64 * ratio).round() as usize).max(1);
    let mut small = Vec::new();
    let pixels = if (sw, sh) == (w, h) {
        rgb
    } else {
        small.reserve(sw * sh * 3);
        for y in 0..sh {
            for x in 0..sw {
                let i = 3 * ((y * h / sh) * w + x * w / sw);
                small.extend_from_slice(&rgb[i..i + 3]);
            }
        }
        &small
    };
    let mut bytes = Vec::new();
    jpeg_encoder::Encoder::new(&mut bytes, quality)
        .encode(
            pixels,
            sw.try_into().ok()?,
            sh.try_into().ok()?,
            jpeg_encoder::ColorType::Rgb,
        )
        .ok()?;
    Some(bytes)
}

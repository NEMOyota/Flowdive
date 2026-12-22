//! Single owner of /backend. Local media, ASR and task authorization are independent.
use crate::shell::{App, Connection};
use base64::{Engine, engine::general_purpose::STANDARD};
use flow_core::{
    Mode, Stamp,
    live::{Chunk, LEGACY_CTX, ROLL, VisualCadence, jpeg, retry_delay},
    wire,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    sync::mpsc,
    task::JoinSet,
    time::{sleep, timeout},
};

struct Picture {
    at: Stamp,
    revision: u64,
    key: Vec<u8>,
    hd: bool,
    bytes: Vec<u8>,
}
struct Images {
    jobs: JoinSet<Option<Picture>>,
    ready: Option<Picture>,
    cadence: VisualCadence,
    sent_at: Option<Instant>,
    source: Option<u64>,
}
impl Images {
    fn prepare(&mut self, app: &App) {
        if !self.jobs.is_empty() {
            return;
        }
        let (frame, hd, now) = {
            let i = app.lock();
            let Some(f) = i.video.as_ref().and_then(|v| v.borrow().clone()) else {
                return;
            };
            let now = i.clock.stamp().ms;
            if !i.clock.mic || !i.clock.active(f.at) || now.saturating_sub(f.at.ms) > 1500 {
                return;
            }
            (f, i.memory.wants_image(now), now)
        };
        if self.source != Some(frame.at.session) {
            self.source = Some(frame.at.session);
            self.ready = None;
            self.cadence = Default::default();
        }
        // Prepare slightly ahead of the next one-second PCM boundary.
        if !self.cadence.due(now + 400, frame.revision, &frame.key, hd) {
            return;
        }
        if let Some(p) = &self.ready
            && p.hd == hd
            && p.revision == frame.revision
            && now.saturating_sub(p.at.ms) < 600
        {
            return;
        }
        self.jobs.spawn_blocking(move || {
            let bounds = if hd { (1280, 720) } else { (768, 432) };
            let bytes = jpeg(&frame.rgb, frame.dims, bounds, 70)?;
            (bytes.len() <= 350000).then_some(Picture {
                at: frame.at,
                revision: frame.revision,
                key: frame.key,
                hd,
                bytes,
            })
        });
    }
    fn take(&mut self, app: &App) -> Option<Picture> {
        let p = self.ready.take()?;
        if self
            .sent_at
            .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
        {
            return None;
        }
        let i = app.lock();
        let current = i.video.as_ref()?.borrow();
        let latest = current.as_ref()?;
        let now = i.clock.stamp().ms;
        (i.clock.active(p.at)
            && self.cadence.due(now + 40, p.revision, &p.key, p.hd)
            && latest.revision == p.revision
            && i.clock.stamp().ms.saturating_sub(p.at.ms) < 1500)
            .then_some(p)
    }
}
#[derive(Clone, Copy)]
struct Sent {
    seq: u64,
    generation: u64,
    utterance: u64,
    epoch: u64,
    listen: bool,
    at: Instant,
}
// A response id identifies one input.append, not a whole user utterance.
fn receive(
    app: &App,
    id: u64,
    value: &Value,
    pending: &mut VecDeque<Sent>,
    finished: &mut Option<Sent>,
) -> Result<(), &'static str> {
    let mut i = app.lock();
    if i.memory.id() != id {
        return Err("会话已结束");
    }
    i.live.metrics.read(value);
    let kind = value["kind"]
        .as_str()
        .or(value["type"].as_str())
        .unwrap_or("");
    match kind {
        "error" | "session.error" | "session.closed" => return Err("语音服务断开"),
        "interrupted" | "response.cancelled" => {
            i.live.silence();
            i.live.output_epoch += 1;
            i.live.responding = false;
            i.memory.interrupt();
            return Ok(());
        }
        _ => {}
    }
    let seq = value["response_id"]
        .as_str()
        .and_then(|s| s.rsplit_once("_resp_"))
        .and_then(|(_, num)| num.parse::<u64>().ok());
    // The backend's asynchronous TTS callback can follow response.done. Accept
    // that tail only for the last matching response and unchanged output epoch.
    let done = kind == "response.done";
    let current = pending
        .iter()
        .find(|s| seq.is_none_or(|n| n == s.seq))
        .copied();
    let Some(sent) = current.or_else(|| {
        finished.filter(|s| {
            kind == "audio" && Some(s.seq) == seq && s.at.elapsed() < Duration::from_secs(3)
        })
    }) else {
        return Ok(());
    };
    if done || kind == "listen" {
        pending.retain(|p| p.seq > sent.seq);
        *finished = Some(Sent {
            at: Instant::now(),
            ..sent
        });
        i.live.responding = false;
    }
    if !i.live.mic
        || i.live.muted
        || sent.listen
        || sent.epoch != i.live.output_epoch
        || sent.generation != i.live.generation
        || sent.utterance != i.clock.stamp().utterance
    {
        return Ok(());
    }
    match kind {
        "text" | "response.done" => {
            let text = value["text"].as_str().unwrap_or("");
            i.memory.spoken(sent.utterance, text, done);
            i.live.responding = !done;
        }
        "audio" if !i.live.speaking => {
            let raw = value["audio"]
                .as_str()
                .filter(|s| s.len() <= 512000)
                .ok_or("语音数据无效")?;
            let bytes = STANDARD.decode(raw).map_err(|_| "语音数据无效")?;
            if !bytes.len().is_multiple_of(4) {
                return Err("语音格式无效");
            }
            if current.is_some() {
                i.live.responding = true;
            }
            let mut q = i.live.play.lock().unwrap();
            if q.len() + bytes.len() / 4 > 72000 {
                q.clear();
                drop(q);
                i.memory.interrupt();
                i.notice("播放积压 · 已清空输出");
            } else {
                for &n in bytes.as_chunks::<4>().0 {
                    let f = f32::from_le_bytes(n);
                    if f.is_finite() {
                        q.push_back(f.clamp(-1., 1.))
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}
async fn connected(
    app: &App,
    link: &Connection,
    id: u64,
    audio: &mut mpsc::Receiver<Chunk>,
) -> Result<(), &'static str> {
    let prompt = app.lock().memory.snapshot();
    let (mut ws, created) = timeout(Duration::from_secs(30), link.duplex(&prompt))
        .await
        .map_err(|_| "语音连接超时")??;
    {
        let mut i = app.lock();
        if i.memory.id() != id {
            return Ok(());
        }
        i.live.metrics.read(&created);
        i.notice("实时语音已连接");
    }
    let mut images = Images {
        jobs: JoinSet::new(),
        ready: None,
        cadence: Default::default(),
        sent_at: None,
        source: None,
    };
    let mut timer = tokio::time::interval(Duration::from_millis(150));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut seq = 0u64;
    let mut pending = VecDeque::<Sent>::new();
    let mut quiet = Instant::now();
    let mut finished = None;
    loop {
        tokio::select! {
            biased;
            chunk = audio.recv() => {
                let Some(chunk) = chunk else { break };
                let (mut listen, epoch) = {
                    let i = app.lock();
                    if i.memory.id() != id || i.clock.mode != Mode::Flow {
                        break;
                    }
                    if !i.live.mic || chunk.generation != i.live.generation {
                        continue;
                    }
                    (
                        chunk.listen || i.live.muted || chunk.epoch != i.live.output_epoch,
                        i.live.output_epoch,
                    )
                };
                // Never wait for a JPEG. Shed video altogether while the audio queue is catching up.
                let image = if audio.is_empty() && pending.len() < 2 {
                    images.take(app)
                } else {
                    None
                };
                // This backend must decode after every prefill. force_listen=true
                // skips that step and can stall the KV cache. Mute via Sent.listen.
                let body = wire::append(
                    &chunk.pcm,
                    image.as_ref().map(|p| p.bytes.as_slice()),
                )
                .ok_or("语音数据无效")?;
                let msg = body.to_string();
                let changed = {
                    let i = app.lock();
                    if i.memory.id() != id || !i.live.mic || i.live.generation != chunk.generation {
                        continue;
                    }
                    let toggled = epoch != i.live.output_epoch;
                    listen |= toggled;
                    toggled || image.as_ref().is_some_and(|p| !i.clock.active(p.at))
                };
                let msg = if changed {
                    wire::append(&chunk.pcm, None)
                        .ok_or("语音数据无效")?
                        .to_string()
                } else {
                    msg
                };
                if !matches!(
                    timeout(Duration::from_secs(3), ws.send(msg.into())).await,
                    Ok(Ok(()))
                ) {
                    let mut i = app.lock();
                    if i.memory.id() == id {
                        i.live.metrics.audio_dropped_chunks += 1
                    }
                    return Err("语音发送中断");
                }
                if let Some(p) = image.filter(|_| !changed) {
                    let mut i = app.lock();
                    if i.memory.id() == id && i.clock.active(p.at) {
                        images.cadence.sent(i.clock.stamp().ms, p.revision, p.key);
                        images.sent_at = Some(Instant::now());
                        if p.hd {
                            i.memory.image_sent()
                        }
                    }
                }
                seq += 1;
                pending.push_back(Sent {
                    seq,
                    at: Instant::now(),
                    generation: chunk.generation,
                    utterance: chunk.utterance,
                    epoch,
                    listen,
                });
            }
            result = ws.next() => {
                let msg = result.and_then(Result::ok).ok_or("语音连接中断")?;
                if msg.is_close() {
                    return Err("语音连接关闭");
                }
                if !msg.is_text() {
                    continue;
                }
                let value: Value = serde_json::from_slice(&msg.into_data()).map_err(|_| "语音协议错误")?;
                if value["kind"] == "audio" || value["kind"] == "text" || value["type"] == "response.done" {
                    quiet = Instant::now();
                }
                receive(app, id, &value, &mut pending, &mut finished)?;
            }
            Some(encoded) = images.jobs.join_next() => {
                images.ready = encoded.ok().flatten();
            }
            _ = timer.tick() => {
                if pending
                    .front()
                    .is_some_and(|s| s.at.elapsed() > Duration::from_secs(20))
                {
                    return Err("语音响应超时");
                }
                let idle = pending.is_empty() && quiet.elapsed() > Duration::from_millis(800);
                if app.lock().live.idle_rollover(idle, link.mini_ctx.unwrap_or(LEGACY_CTX)) {
                    let _ = timeout(Duration::from_millis(350), ws.close(None)).await;
                    return Err(ROLL);
                }
                images.prepare(app);
            }
        }
    }
    let _ = timeout(Duration::from_millis(250), ws.close(None)).await;
    Ok(())
}
pub async fn run(app: Arc<App>, link: Arc<Connection>, id: u64, mut audio: mpsc::Receiver<Chunk>) {
    let mut failures = 0;
    loop {
        let enabled = {
            let i = app.lock();
            if i.memory.id() != id || i.clock.mode != Mode::Flow {
                return;
            }
            i.live.mic
        };
        if !enabled {
            sleep(Duration::from_millis(150)).await;
            continue;
        }
        let started = Instant::now();
        let Err(reason) = connected(&app, &link, id, &mut audio).await else {
            return;
        };
        {
            let mut i = app.lock();
            if i.memory.id() != id || i.clock.mode != Mode::Flow {
                return;
            }
            if i.live.responding || !i.live.play.lock().unwrap().is_empty() {
                i.memory.interrupt()
            }
            i.live.responding = false;
            i.live.silence();
            i.live.metrics.reconnect(reason);
            i.notice(format!("{reason} · 正在恢复会话"));
        }
        if reason == ROLL || started.elapsed() > Duration::from_secs(20) {
            failures = 0
        }
        if reason == ROLL {
            sleep(Duration::from_millis(120)).await;
        } else {
            sleep(retry_delay(failures)).await;
            failures = failures.saturating_add(1);
        }
    }
}

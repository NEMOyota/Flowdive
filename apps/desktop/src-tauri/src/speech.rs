use flow_core::{
    echo::{Clean, Diagnostics, Echo, Reference, Scene},
    session::Source,
};
// The default pipeline has no playback device, companion or video stream.
use crate::shell::App;
use flow_core::live::Playback;

use cpal::{
    SampleFormat, Stream,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use flow_core::{
    Event, Stamp,
    audio::{Edge, Vad},
};
use flow_transport::Connection;

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{mpsc, watch},
    time::timeout,
};
// A mode change can discard an AEC instance while the last buffer is still
// audible. A new instance must not send that unreferenced tail for recognition.
static LAST_RENDER: AtomicU64 = AtomicU64::new(0);
fn tick() -> u64 {
    static BASE: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    BASE.get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
        + 1
}

type AudioResult<T> = Result<T, &'static str>;
#[derive(Clone)]
pub enum Backend {
    Windows,
    Paraformer(Arc<Connection>),
    Duplex(Arc<Connection>),
}
impl Backend {
    fn source(&self) -> Source {
        match self {
            Self::Windows => Source::WindowsSpeech,
            Self::Paraformer(_) | Self::Duplex(_) => Source::Paraformer,
        }
    }
    async fn transcribe(&self, pcm: Vec<i16>) -> AudioResult<String> {
        match self {
            Self::Windows => crate::sapi::transcribe(pcm).await,
            Self::Paraformer(link) | Self::Duplex(link) => link.transcribe(&pcm).await,
        }
    }
}
pub(crate) mod mic;
fn speaker(
    play: Playback,
    fault: Arc<AtomicBool>,
    reference: Arc<Mutex<Reference>>,
) -> AudioResult<Stream> {
    let dev = cpal::default_host()
        .default_output_device()
        .ok_or("请连接音频输出设备")?;
    let cfg = dev
        .default_output_config()
        .map_err(|_| "无法使用音频输出设备")?;
    if cfg.sample_format() != SampleFormat::F32 {
        return Err("需要浮点 WASAPI 输出");
    }
    let (rate, ch) = (cfg.sample_rate().0, cfg.channels() as usize);
    let mut phase = 0;
    let mut ref_phase = 0;
    let stream = dev
        .build_output_stream(
            &cfg.into(),
            move |out: &mut [f32], _| {
                out.fill(0.);
                if let Ok(mut q) = play.try_lock() {
                    for f in out.chunks_exact_mut(ch) {
                        f.fill(q.front().copied().unwrap_or(0.));
                        phase += 24000;
                        while phase >= rate {
                            phase -= rate;
                            q.pop_front();
                        }
                    }
                }
                // Take the reference AFTER mixing, resampling, queue underflows and mute.
                if out.iter().any(|&x| x.abs() > 0.0001) {
                    LAST_RENDER.store(tick(), Ordering::Release);
                }
                let mut r = reference.lock().unwrap();
                for f in out.chunks_exact(ch) {
                    ref_phase += 16000;
                    while ref_phase >= rate {
                        ref_phase -= rate;
                        r.push((f[0] * 32767.) as i16)
                    }
                }
            },
            move |_| fault.store(true, Ordering::Release),
            None,
        )
        .map_err(|_| "无法打开音频输出")?;
    stream.play().map_err(|_| "音频输出启动失败")?;
    Ok(stream)
}
pub async fn run(
    app: Arc<App>,
    backend: Backend,
    id: u64,
    generation: u64,
    play: Playback,
    scene: watch::Receiver<Scene>,
) {
    if let Err(error) = pipeline(&app, backend, id, generation, play, scene).await {
        let mut i = app.lock();
        if i.memory.id() == id && i.live.generation == generation {
            i.clock.microphone(false);
            i.live.microphone(false);
            i.notice(error);
        }
    }
}
async fn pipeline(
    app: &Arc<App>,
    backend: Backend,
    id: u64,
    generation: u64,
    play: Playback,
    mut scene: watch::Receiver<Scene>,
) -> AudioResult<()> {
    let duplex = matches!(&backend, Backend::Duplex(_));
    let (tx, mut raw) = mpsc::channel(12);
    let (clean, mut blocks) = mpsc::channel(6);
    let reference = Arc::new(Mutex::new(Reference::default()));
    let tap = reference.clone();
    let device = if duplex {
        cpal::default_host()
            .default_output_device()
            .and_then(|d| d.name().ok())
            .unwrap_or_default()
    } else {
        String::new()
    };
    let worker = std::thread::Builder::new()
        .name("flow-aec".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let mut echo = None;
            let mut active = Scene::Auto;
            let mut quiet_until = 0;
            while let Some(raw) = raw.blocking_recv() {
                if !duplex {
                    if clean
                        .blocking_send(Clean {
                            samples: raw,
                            info: Diagnostics::default(),
                        })
                        .is_err()
                    {
                        break;
                    }
                    continue;
                }
                let next = scene.borrow_and_update().resolve(&device);
                if next != active {
                    active = next;
                    echo = if active == Scene::Speaker {
                        let Ok(e) = Echo::new() else { return };
                        Some(e)
                    } else {
                        None
                    };
                    let prior = LAST_RENDER.load(Ordering::Acquire);
                    if prior > 0 {
                        quiet_until = prior + 460
                    }
                }
                let render = tap.lock().unwrap().take();
                let mut block = if let Some(e) = &mut echo {
                    let Ok(block) = e.process(&render, &raw) else {
                        break;
                    };
                    block
                } else {
                    Clean {
                        samples: raw,
                        info: Diagnostics {
                            scene: active,
                            ..Default::default()
                        },
                    }
                };
                // On a scene switch don't promote the previous speaker's acoustic tail to a command.
                if tick() < quiet_until {
                    block.samples.fill(0);
                    block.info.suppressed = true
                }
                if clean.blocking_send(block).is_err() {
                    break;
                }
            }
        })
        .map_err(|_| "音频处理线程启动失败")?;
    let fault = Arc::new(AtomicBool::new(false));
    let output = duplex.then(|| speaker(play.clone(), fault.clone(), reference));
    if matches!(output, Some(Err(_))) {
        let mut i = app.lock();
        if i.memory.id() != id || i.live.generation != generation {
            return Ok(());
        }
        i.clock.replies = false;
        let scene = i.scene;
        i.live.configure(false, scene);
        i.notice("输出设备不可用，已静音");
    }
    let microphone = mic::open(tx, fault.clone())?;
    let mut asr = tokio::task::JoinSet::<(Stamp, u64, AudioResult<String>)>::new();
    let mut vad = Vad::default();
    let mut buf = Vec::with_capacity(16000);
    let mut listen = false;
    let mut speaking = None;
    let mut gate = flow_core::echo::NearEnd::default();
    loop {
        tokio::select! {
            block = blocks.recv() => {
                if fault.load(Ordering::Acquire) {
                    return Err("音频设备异常，请重新打开麦克风");
                }
                let Clean {
                    samples: block,
                    info,
                } = block.ok_or("麦克风或回声消除中断，已停止语音")?;
                let mut i = app.lock();
                if i.memory.id() != id || i.live.generation != generation || !i.clock.mic {
                    break;
                }
                i.diag = info;
                if speaking.is_some() {
                    gate.feed(info, &block)
                }
                match vad.feed(&block) {
                    Edge::Start => {
                        gate.start(info);
                        crate::native_input::cancel();
                        i.clear_review();
                        i.memory.cancel("语音打断，已中止");
                        if i.live.responding || !play.lock().unwrap().is_empty() {
                            i.memory.interrupt()
                        }
                        i.live.speaking = true;
                        i.live.responding = false;
                        i.live.silence();
                        if let Some(stamp) = i.clock.record(Event::VoiceStart) {
                            i.memory.start_recognition(stamp,backend.source());
                            speaking = Some((stamp, crate::native_input::serial()));
                        }
                        i.notice("正在听 · 操作冻结");
                    }
                    Edge::End(utterance) => {
                        i.clock.record(Event::VoiceEnd);
                        i.live.speaking = false;
                        if let Some((stamp, serial)) = speaking.take()
                            && i.clock.same_utterance(stamp)
                            && i.clock.same_turn(stamp)
                            && gate.allow()
                        {
                            if asr.len() < 6 {
                                let c = backend.clone();
                                asr.spawn(async move { (stamp, serial, c.transcribe(utterance).await) });
                                i.live.pending_asr = asr.len();
                                i.notice("识别语音中");
                            } else {
                                i.notice("转写队列已满，未提交指令")
                            }
                        } else {
                            i.notice("语音受干扰，未提交指令")
                        }
                    }
                    Edge::Discarded => {
                        i.clock.record(Event::VoiceEnd);
                        i.live.speaking = false;
                        speaking = None;
                        i.notice("语音过长，整段已忽略 · 请分成短句");
                    }
                    Edge::None => {}
                }
                if !duplex {
                    continue;
                }
                if buf.is_empty() {
                    i.clock.record(Event::Audio);
                }
                listen |= i.live.muted;
                buf.extend_from_slice(&block);
                if buf.len() == 16000 {
                    let utterance = i.clock.stamp().utterance;
                    if !i.live.queue(std::mem::take(&mut buf), utterance, listen) {
                        i.notice("语音积压 · 已计入丢包");
                    }
                    listen = false;
                }
            }
            Some(done) = asr.join_next() => {
                let mut i = app.lock();
                if i.memory.id() != id || i.live.generation != generation {
                    break;
                }
                i.live.pending_asr = asr.len();
                if let Ok((stamp, serial, result)) = done {
                    if !i.clock.same_utterance(stamp) || !i.clock.same_turn(stamp) {
                        continue;
                    }
                    match result {
                        Ok(text) if !text.trim().is_empty() && !text.chars().any(char::is_control) => {
                            if i.record_speech(stamp,serial,&text) {
                                drop(i);
                                if let Err(reason)=app.submit(text, Some((stamp, serial)),stamp.session) {
                                    let mut state=app.lock();
                                    if state.clock.current(stamp){ state.notice(reason); }
                                }
                            }
                        }
                        Ok(_) => i.notice("没有识别到完整的单行指令"),
                        Err(e) => i.notice(e),
                    }
                } else {
                    i.notice("语音识别已中断");
                }
            }
            _=tokio::time::sleep(Duration::from_secs(2))=>return Err("麦克风超时")
        }
    }
    drop(microphone);
    drop(output);
    drop(blocks);
    asr.abort_all();
    let _ = timeout(
        Duration::from_millis(400),
        tokio::task::spawn_blocking(move || worker.join()),
    )
    .await;
    Ok(())
}

use flow_core::echo::{Clean, Diagnostics, Echo, Reference, Scene};
// cpal uses WASAPI on Windows. One microphone feeds both the local detector and the remote branches.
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
fn mic(tx: mpsc::Sender<[i16; 320]>, fault: Arc<AtomicBool>) -> AudioResult<Stream> {
    let device = cpal::default_host()
        .default_input_device()
        .ok_or("未检测到麦克风")?;
    let config = device
        .default_input_config()
        .map_err(|_| "无法读取麦克风")?;
    let rate = config.sample_rate().0;
    let channels = config.channels() as usize;
    if config.sample_format() != SampleFormat::F32 || rate < 16000 {
        return Err("需要浮点 WASAPI 麦克风");
    }
    let (mut block, mut n, mut phase) = ([0i16; 320], 0, 0);
    let fail = fault.clone();
    let stream = device
        .build_input_stream(
            &config.into(),
            move |samples: &[f32], _| {
                for input in samples.chunks_exact(channels) {
                    phase += 16000;
                    if phase < rate {
                        continue;
                    }
                    phase -= rate;
                    block[n] = (input.iter().sum::<f32>() * 32767. / channels as f32) as i16;
                    n += 1;
                    if n == 320 {
                        n = 0;
                        if tx.try_send(block).is_err() {
                            fault.store(true, Ordering::Release);
                            break;
                        }
                    }
                }
            },
            move |_| fail.store(true, Ordering::Release),
            None,
        )
        .map_err(|_| "打开麦克风失败")?;
    stream.play().map_err(|_| "麦克风启动失败")?;
    Ok(stream)
}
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
    link: Arc<Connection>,
    id: u64,
    generation: u64,
    play: Playback,
    scene: watch::Receiver<Scene>,
) {
    if let Err(error) = pipeline(&app, link, id, generation, play, scene).await {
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
    link: Arc<Connection>,
    id: u64,
    generation: u64,
    play: Playback,
    mut scene: watch::Receiver<Scene>,
) -> AudioResult<()> {
    let (tx, mut raw) = mpsc::channel(12);
    let (clean, mut blocks) = mpsc::channel(6);
    let reference = Arc::new(Mutex::new(Reference::default()));
    let tap = reference.clone();
    let device = cpal::default_host()
        .default_output_device()
        .and_then(|d| d.name().ok())
        .unwrap_or_default();
    let worker = std::thread::Builder::new()
        .name("flow-aec".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let mut echo = None;
            let mut active = Scene::Auto;
            let mut quiet_until = 0;
            while let Some(raw) = raw.blocking_recv() {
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
    let output = speaker(play.clone(), fault.clone(), reference);
    if output.is_err() {
        let mut i = app.lock();
        if i.memory.id() != id || i.live.generation != generation {
            return Ok(());
        }
        i.clock.replies = false;
        let scene = i.scene;
        i.live.configure(false, scene);
        i.notice("输出设备不可用，已静音");
    }
    let microphone = mic(tx, fault.clone())?;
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
                            i.memory.voice_start(stamp);
                            speaking = Some((stamp, crate::native_input::serial()));
                        }
                        i.notice("正在听 · 操作冻结");
                    }
                    Edge::End(utterance) => {
                        i.clock.record(Event::VoiceEnd);
                        i.live.speaking = false;
                        if let Some((stamp, serial)) = speaking.take()
                            && gate.allow()
                        {
                            if asr.len() < 6 {
                                let c = link.clone();
                                asr.spawn(async move { (stamp, serial, c.transcribe(&utterance).await) });
                                i.live.pending_asr = asr.len();
                            } else {
                                i.notice("转写队列已满，未提交指令")
                            }
                        } else {
                            i.notice("语音受干扰，未提交指令")
                        }
                    }
                    Edge::None => {}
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
                    match result {
                        Ok(text) => {
                            i.memory.transcript(stamp, &text);
                            // Late ASR stays in conversation only. Never re-arm a cancelled action.
                            if serial == crate::native_input::serial()
                                && i.clock.same_utterance(stamp)
                                && i.clock.current(stamp)
                                && i.clock.same_turn(stamp)
                            {
                                drop(i);
                                let _ = app.submit(text, Some((stamp, serial)));
                            }
                        }
                        Err(e) => i.notice(e),
                    }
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

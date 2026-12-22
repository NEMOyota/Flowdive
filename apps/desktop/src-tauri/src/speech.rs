use flow_core::echo::{Clean, Diagnostics, Echo, Reference, Scene};
// cpal uses WASAPI on Windows. One microphone feeds both the local detector and the remote branches.
use crate::{capture::Frame, shell::App};
use base64::{Engine, engine::general_purpose::STANDARD};
use cpal::{
    SampleFormat, Stream,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use flow_core::{
    Event, Stamp,
    audio::{Edge, Vad},
    wire,
};
use flow_transport::Connection;
use futures_util::{SinkExt, StreamExt};
use std::{
    collections::VecDeque,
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
type Playback = Arc<Mutex<VecDeque<f32>>>;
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
async fn companion(
    app: Arc<App>,
    link: Arc<Connection>,
    session: u64,
    video: watch::Receiver<Option<Frame>>,
    mut audio: watch::Receiver<Vec<i16>>,
    play: Playback,
    mute: Arc<AtomicBool>,
) -> AudioResult<()> {
    let mut ws = timeout(Duration::from_secs(30), link.duplex())
        .await
        .map_err(|_| "语音连接超时")??;
    if !app.active(session) {
        return Ok(());
    }
    app.lock().notice("实时回答已连接");
    let mut last = None;
    loop {
        tokio::select! {
         changed=audio.changed()=>{
          if changed.is_err(){break}
          let pcm=audio.borrow_and_update().clone();
          if !app.active(session){break}
          let current=video.borrow().clone();
          let image=current.as_ref().filter(|f|last.is_none_or(|ms|f.at.ms>=ms+2000)&&app.lock().clock.stamp().ms.saturating_sub(f.at.ms)<1500);
          if let Some(f)=image{last=Some(f.at.ms)}
          let body=wire::append(&pcm,image.map(|f|f.jpeg.as_slice())).ok_or("语音数据无效")?;
          timeout(Duration::from_secs(2),ws.send(body.to_string().into())).await.map_err(|_|"语音连接积压")?.map_err(|_|"陪看连接中断")?;
         }
         result=ws.next()=>{
          let msg=result.and_then(Result::ok).ok_or("陪看连接中断")?;
          if !msg.is_text(){continue}
          let value:serde_json::Value=serde_json::from_slice(&msg.into_data()).map_err(|_|"陪看协议错误")?;
          let kind=value["kind"].as_str().or(value["type"].as_str()).unwrap_or("");
          match kind{
           "audio" if !mute.load(Ordering::Acquire)=>{
             let raw=value["audio"].as_str().ok_or("音频无效")?;
             if raw.len()>512000{return Err("音频过长")}
             let bytes=STANDARD.decode(raw).map_err(|_|"音频无效")?;
             let mut q=play.lock().unwrap();
             if q.len()+bytes.len()/4>72000{q.clear();return Err("语音播放积压")}
             if !mute.load(Ordering::Acquire){
               for &n in bytes.as_chunks::<4>().0{let f=f32::from_le_bytes(n);if f.is_finite(){q.push_back(f.clamp(-1.,1.))}}
             }
           }
           "interrupted"|"response.cancelled"=>play.lock().unwrap().clear(),
           "error"|"session.closed"|"session.error"=>return Err("陪看已断开"),
           _=>{} // Never route model speech, text or captions into the action or transcription path.
          }
         }
        }
    }
    let _ = timeout(Duration::from_millis(250), ws.close(None)).await;
    Ok(())
}
pub async fn run(
    app: Arc<App>,
    link: Arc<Connection>,
    session: u64,
    video: watch::Receiver<Option<Frame>>,
    replies: bool,
    scene: Scene,
) {
    let result = pipeline(&app, link, session, video, replies, scene).await;
    let mut i = app.lock();
    if let Err(e) = result
        && i.clock.stamp().session == session
    {
        i.clock.microphone(false);
        i.notice(e);
    }
}
async fn pipeline(
    app: &Arc<App>,
    link: Arc<Connection>,
    session: u64,
    video: watch::Receiver<Option<Frame>>,
    replies: bool,
    scene: Scene,
) -> AudioResult<()> {
    let (tx, mut raw) = mpsc::channel(6);
    let (clean, mut blocks) = mpsc::channel(4);
    let reference = Arc::new(Mutex::new(Reference::default()));
    let tap = reference.clone();
    let device = cpal::default_host()
        .default_output_device()
        .and_then(|d| d.name().ok())
        .unwrap_or_default();
    let active = scene.resolve(&device);
    let worker = std::thread::Builder::new()
        .name("flow-aec".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let mut echo = if active == Scene::Speaker && replies {
                let Ok(e) = Echo::new() else { return };
                Some(e)
            } else {
                None
            };
            while let Some(raw) = raw.blocking_recv() {
                let block = if let Some(e) = &mut echo {
                    let render = tap.lock().unwrap().take();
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
                if clean.blocking_send(block).is_err() {
                    break;
                }
            }
        })
        .map_err(|_| "音频处理线程启动失败")?;
    let fault = Arc::new(AtomicBool::new(false));
    let prior = LAST_RENDER.load(Ordering::Acquire);
    let quiet_until = if prior == 0 { 0 } else { prior + 460 };
    let microphone = mic(tx, fault.clone())?;
    let play = Arc::new(Mutex::new(VecDeque::new()));
    let mute = Arc::new(AtomicBool::new(false));
    let (send, rx) = watch::channel(Vec::new());
    let mut duplex = tokio::task::JoinSet::new();
    let output = if replies {
        Some(speaker(play.clone(), fault.clone(), reference)?)
    } else {
        None
    };
    if replies {
        app.lock().notice("连接实时回答中");
        duplex.spawn(companion(
            app.clone(),
            link.clone(),
            session,
            video,
            rx,
            play.clone(),
            mute.clone(),
        ));
    }
    let mut asr = tokio::task::JoinSet::<(Stamp, u64, AudioResult<String>)>::new();
    let mut vad = Vad::default();
    let mut buf = Vec::new();
    let mut speaking = None;
    let mut gate = flow_core::echo::NearEnd::default();
    loop {
        tokio::select! {
         biased;
         block=blocks.recv()=>{
           if fault.load(Ordering::Acquire){return Err("音频设备异常，已停止语音")}
           if !app.active(session){break}
           let Clean{samples:block,info}=block.ok_or("麦克风或回声消除中断，已停止语音")?;
           app.lock().diag=info;
           if tick()<quiet_until{continue}
           if speaking.is_some(){gate.feed(info,&block)}
           match vad.feed(&block){
            Edge::Start=>{
             gate.start(info);crate::native_input::cancel();
             mute.store(true,Ordering::Release);play.lock().unwrap().clear();
             let mut i=app.lock();i.clear_review();speaking=i.clock.record(Event::VoiceStart).map(|stamp|(stamp,crate::native_input::serial()));i.notice("正在听 · 操作冻结");
            }
            Edge::End(utterance)=>{
             let mut i=app.lock();i.clock.record(Event::VoiceEnd);mute.store(false,Ordering::Release);
             if let Some((stamp,id))=speaking.take() && i.clock.same_utterance(stamp) && id==crate::native_input::serial() && gate.allow(){
              let c=link.clone();asr.abort_all();asr.spawn(async move{(stamp,id,c.transcribe(&utterance).await)});
             }else{i.notice("语音受干扰或已接管，未提交指令")}
            }
            Edge::None=>{}
           }
           if buf.is_empty(){app.lock().clock.record(Event::Audio);}
           buf.extend_from_slice(&block);
           if buf.len()==16000{
             if !duplex.is_empty(){send.send_replace(std::mem::take(&mut buf));}
             buf.clear();
           }
         }
         Some(done)=asr.join_next()=>{
          if let Ok((stamp,id,result))=done && id==crate::native_input::serial(){match result{
           Ok(text)=>{let _=app.submit(text,Some(stamp));}
           Err(e)=>app.lock().notice(e)
          }}
         }
         Some(done)=duplex.join_next()=>{
           play.lock().unwrap().clear();
           let mut i=app.lock();i.clock.replies=false;
           i.notice(done.ok().and_then(Result::err).unwrap_or("实时回答已停止"));
         }
         _=tokio::time::sleep(Duration::from_secs(2))=>return Err("麦克风超时")
        }
    }
    drop(microphone);
    drop(output);
    drop(blocks);
    drop(send);
    asr.abort_all();
    let _ = timeout(Duration::from_millis(400), duplex.join_next()).await;
    let _ = tokio::task::spawn_blocking(move || worker.join()).await;
    Ok(())
}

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
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{mpsc, watch},
    time::timeout,
};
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
fn speaker(play: Playback, fault: Arc<AtomicBool>) -> AudioResult<Stream> {
    let dev = cpal::default_host()
        .default_output_device()
        .ok_or("请连接耳机")?;
    let cfg = dev.default_output_config().map_err(|_| "无法使用耳机")?;
    if cfg.sample_format() != SampleFormat::F32 {
        return Err("需要浮点 WASAPI 输出");
    }
    let (rate, ch) = (cfg.sample_rate().0, cfg.channels() as usize);
    let mut phase = 0;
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
               for n in bytes.chunks_exact(4){let f=f32::from_le_bytes(n.try_into().unwrap());if f.is_finite(){q.push_back(f.clamp(-1.,1.))}}
             }
           }
           "interrupted"|"response.cancelled"=>play.lock().unwrap().clear(),
           "error"|"session.closed"|"session.error"=>return Err("陪看已断开"),
           _=>{} // Never route model speech, text or captions into the action or transcription path.
          }
         }
        }
    }
    Ok(())
}
pub async fn run(
    app: Arc<App>,
    link: Arc<Connection>,
    session: u64,
    video: watch::Receiver<Option<Frame>>,
    replies: bool,
) {
    let result = pipeline(&app, link, session, video, replies).await;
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
) -> AudioResult<()> {
    let (tx, mut blocks) = mpsc::channel(10);
    let fault = Arc::new(AtomicBool::new(false));
    let _mic = mic(tx, fault.clone())?;
    let play = Arc::new(Mutex::new(VecDeque::new()));
    let mute = Arc::new(AtomicBool::new(false));
    let (send, rx) = watch::channel(Vec::new());
    let mut duplex = tokio::task::JoinSet::new();
    let output = if replies {
        Some(speaker(play.clone(), fault.clone())?)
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
    let mut asr = tokio::task::JoinSet::<(Stamp, AudioResult<String>)>::new();
    let mut vad = Vad::default();
    let mut buf = Vec::new();
    let mut speaking = None;
    loop {
        tokio::select! {
         biased;
         block=blocks.recv()=>{
           if fault.load(Ordering::Acquire){return Err("音频设备异常，已停止语音")}
           if !app.active(session){break}
           let block=block.ok_or("麦克风中断")?;
           match vad.feed(&block){
            Edge::Start=>{
             mute.store(true,Ordering::Release);play.lock().unwrap().clear();
             let mut i=app.lock();speaking=i.clock.record(Event::VoiceStart);i.notice("正在听 · 操作冻结");
            }
            Edge::End(utterance)=>{
             let mut i=app.lock();i.clock.record(Event::VoiceEnd);mute.store(false,Ordering::Release);
             if let Some(stamp)=speaking.take() && i.clock.same_utterance(stamp){
              let c=link.clone();asr.abort_all();asr.spawn(async move{(stamp,c.transcribe(&utterance).await)});
             }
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
          if let Ok((stamp,result))=done{match result{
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
    drop(output);
    Ok(())
}

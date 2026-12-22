//! Real production WebSocket handshake, queue and supervision over in-memory byte pipes.
//! No microphone, SSH server, model, or local listening port.
#[path = "../src/companion.rs"]
mod companion;
use flow_core::{
    Event, Scope, Stamp, Timeline,
    echo::Scene,
    live::{ROLL, Voice},
    session::{SessionManager, Source},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::{
    io::DuplexStream,
    sync::{mpsc, watch},
    time::{Duration, sleep, timeout},
};
use tokio_tungstenite::{WebSocketStream, accept_async, tungstenite::Message};
type Socket = WebSocketStream<DuplexStream>;
mod shell {
    use super::*;
    #[derive(Clone)]
    pub struct Frame {
        pub at: Stamp,
        pub key: Vec<u8>,
        pub revision: u64,
        pub rgb: Vec<u8>,
        pub dims: (usize, usize),
    }
    #[derive(Default)]
    pub struct Inner {
        pub memory: SessionManager,
        pub clock: Timeline,
        pub live: Voice,
        pub video: Option<watch::Receiver<Option<Frame>>>,
    }
    impl Inner {
        pub fn notice(&mut self, _: impl Into<String>) {}
    }
    #[derive(Default)]
    pub struct App(Mutex<Inner>);
    impl App {
        pub fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
            self.0.lock().unwrap()
        }
    }
    pub struct Connection {
        pub tx: mpsc::Sender<DuplexStream>,
        pub mini_ctx: Option<u64>,
    }
    impl Connection {
        pub async fn duplex(&self, prompt: &str) -> Result<(Socket, Value), &'static str> {
            let (a, b) = tokio::io::duplex(256 * 1024);
            self.tx.send(b).await.map_err(|_| "closed")?;
            flow_transport::open_duplex(a, prompt).await
        }
    }
}
struct Fixture {
    app: Arc<shell::App>,
    rx: mpsc::Receiver<DuplexStream>,
    job: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.job.abort()
    }
}
async fn receive(ws: &mut Socket) -> Value {
    let m = timeout(Duration::from_secs(3), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_slice(&m.into_data()).unwrap()
}
async fn emit(ws: &mut Socket, v: Value) {
    ws.send(Message::text(v.to_string())).await.unwrap();
}
impl Fixture {
    fn new() -> Self {
        Self::with_capacity(None)
    }
    fn with_capacity(mini_ctx: Option<u64>) -> Self {
        let app = Arc::new(shell::App::default());
        let (id, audio) = {
            let mut i = app.lock();
            i.clock.start(true, true);
            i.clock.microphone(true);
            (i.memory.id(), i.live.microphone(true).unwrap())
        };
        let (tx, rx) = mpsc::channel(1);
        let link = Arc::new(shell::Connection { tx, mini_ctx });
        let job = tokio::spawn(companion::run(app.clone(), link, id, audio));
        Self { app, rx, job }
    }
    async fn accept(&mut self, name: &str) -> (Socket, String) {
        let b = timeout(Duration::from_secs(4), self.rx.recv())
            .await
            .unwrap()
            .unwrap();
        let mut ws = accept_async(b).await.unwrap();
        let init = receive(&mut ws).await;
        assert_eq!(init["type"], "session.init");
        let prompt = init["payload"]["system_prompt"].as_str().unwrap();
        assert!(prompt.contains("语音助手"));
        emit(
            &mut ws,
            json!({"type":"session.created","session_id":name,"metrics":{"kv_cache_length":82}}),
        )
        .await;
        (ws, prompt.to_owned())
    }
    fn send(&self) {
        let mut i = self.app.lock();
        let utterance = i.clock.stamp().utterance;
        assert!(i.live.queue(vec![1; 16000], utterance, false));
    }
    fn remember(&self) {
        let mut i = self.app.lock();
        let s = i.clock.record(Event::Typed("记住青松47".into())).unwrap();
        i.memory.record(s, Source::Typed, "记住青松47");
    }
}
#[tokio::test]
async fn mute_scene_and_capture_change_keep_one_real_websocket() {
    let mut f = Fixture::new();
    let (mut ws, _) = f.accept("first").await;
    for (n, replies, scene, scope) in [
        (
            1,
            false,
            Scene::Speaker,
            Scope::Window { hwnd: 15, pid: 30 },
        ),
        (2, true, Scene::Headset, Scope::Monitor(1)),
        (3, true, Scene::Auto, Scope::Monitor(0)),
    ] {
        {
            let mut i = f.app.lock();
            i.live.configure(replies, scene);
            i.clock.select(scope);
        }
        f.send();
        let p = receive(&mut ws).await;
        assert_eq!(p["input"]["force_listen"], false);
        emit(&mut ws,json!({"type":"response.output.delta","kind":"listen","response_id":format!("first_resp_{n}")})).await;
    }
    assert!(f.rx.try_recv().is_err());
    assert_eq!(f.app.lock().live.metrics.session_id, "first");
}
#[tokio::test]
async fn local_mute_advances_kv_but_never_plays_muted_audio() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut f = Fixture::with_capacity(Some(24576));
    let (mut ws, _) = f.accept("mute").await;
    f.app.lock().live.configure(false, Scene::Speaker);
    f.send();
    assert_eq!(receive(&mut ws).await["input"]["force_listen"], false);
    let voice = json!({"type":"response.output.delta","kind":"audio","response_id":"mute_resp_1","audio":STANDARD.encode(0.25f32.to_le_bytes())});
    emit(&mut ws, voice.clone()).await;
    emit(&mut ws,json!({"type":"response.done","response_id":"mute_resp_1","text":"不应进入记忆","metrics":{"kv_cache_length":7090}})).await;
    timeout(Duration::from_secs(2), async {
        while f.app.lock().live.metrics.kv_cache_length != Some(7090) {
            tokio::task::yield_now().await
        }
    })
    .await
    .unwrap();
    {
        let mut i = f.app.lock();
        assert!(i.live.play.lock().unwrap().is_empty());
        assert!(!i.memory.query("测试").contains("不应进入记忆"));
        i.live.configure(true, Scene::Speaker);
    }
    emit(&mut ws, voice).await;
    f.send();
    receive(&mut ws).await;
    emit(&mut ws,json!({"type":"response.output.delta","kind":"audio","response_id":"mute_resp_2","audio":STANDARD.encode(0.5f32.to_le_bytes())})).await;
    timeout(Duration::from_secs(2), async {
        while f.app.lock().live.play.lock().unwrap().is_empty() {
            tokio::task::yield_now().await
        }
    })
    .await
    .unwrap();
    let i = f.app.lock();
    assert_eq!(i.live.play.lock().unwrap().as_slices().0, &[0.5]);
    assert_eq!(i.live.metrics.reconnects, 0);
}
#[tokio::test]
async fn expanded_window_reconnects_at_18432_and_restores_memory() {
    let mut f = Fixture::with_capacity(Some(24576));
    let (mut ws, _) = f.accept("old").await;
    f.remember();
    for (seq, kv) in [(1, 6200), (2, 18431), (3, 18432)] {
        f.send();
        receive(&mut ws).await;
        emit(&mut ws,json!({"type":"response.output.delta","kind":"listen","response_id":format!("old_resp_{seq}"),"metrics":{"kv_cache_length":kv}})).await;
        if kv < 18432 {
            sleep(Duration::from_millis(1100)).await;
            let i = f.app.lock();
            assert_eq!(i.live.metrics.kv_cache_length, Some(kv));
            assert_eq!(i.live.metrics.reconnects, 0);
        }
    }
    let (_ws, prompt) = f.accept("fresh").await;
    assert!(prompt.contains("青松47"));
    let i = f.app.lock();
    assert_eq!(i.live.metrics.reconnects, 1);
    assert_eq!(i.live.metrics.last_reconnect_reason, ROLL);
}
#[tokio::test]
async fn broken_socket_reconnects_with_latest_history() {
    let mut f = Fixture::new();
    let (ws, first) = f.accept("old").await;
    assert!(!first.contains("青松"));
    f.remember();
    drop(ws);
    let (_ws, second) = f.accept("new").await;
    assert!(second.contains("青松47"));
    assert_eq!(f.app.lock().live.metrics.reconnects, 1);
}
#[tokio::test]
async fn real_rollover_waits_for_silence_and_refreshes_prompt() {
    let mut f = Fixture::new();
    let (mut ws, _) = f.accept("old").await;
    f.app.lock().live.speaking = true;
    f.send();
    receive(&mut ws).await;
    emit(&mut ws,json!({"type":"response.output.delta","kind":"listen","response_id":"old_resp_1","metrics":{"kv_cache_length":6200,"vision_tokens":64,"vision_slices":1}})).await;
    sleep(Duration::from_millis(1150)).await;
    assert_eq!(f.app.lock().live.metrics.vision_tokens, Some(64));
    assert_eq!(f.app.lock().live.metrics.reconnects, 0);
    f.remember();
    f.app.lock().live.speaking = false;
    let (_ws, second) = f.accept("fresh").await;
    assert!(second.contains("青松47"));
    assert_eq!(f.app.lock().live.metrics.last_reconnect_reason, ROLL);
}
#[tokio::test]
async fn text_deltas_and_done_reach_qwen_once() {
    let mut f = Fixture::new();
    let (mut ws, _) = f.accept("s").await;
    {
        let mut i = f.app.lock();
        let s = i.clock.record(Event::VoiceStart).unwrap();
        i.memory.voice_start(s);
        i.memory.transcript(s, "两种选择");
        i.clock.record(Event::VoiceEnd);
    }
    f.send();
    receive(&mut ws).await;
    emit(&mut ws,json!({"type":"response.output.delta","kind":"text","response_id":"s_resp_1","text":"乙方案"})).await;
    emit(&mut ws,json!({"type":"response.done","response_id":"s_resp_1","text":"乙方案","metrics":{"kv_cache_length":301}})).await;
    timeout(Duration::from_secs(2), async {
        while f.app.lock().live.metrics.kv_cache_length != Some(301) {
            tokio::task::yield_now().await
        }
    })
    .await
    .unwrap();
    let i = f.app.lock();
    assert_eq!(i.memory.query("打开第二个").matches("乙方案").count(), 1);
    assert!(!i.clock.armed(i.clock.stamp()));
}

#[tokio::test]
async fn delayed_tts_after_done_stops_at_mute_epoch() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut f = Fixture::new();
    let (mut ws, _) = f.accept("s").await;
    f.send();
    receive(&mut ws).await;
    let late = json!({"type":"response.output.delta","kind":"audio","response_id":"s_resp_1","audio":STANDARD.encode(0.5f32.to_le_bytes())});
    emit(
        &mut ws,
        json!({"type":"response.done","response_id":"s_resp_1","text":""}),
    )
    .await;
    emit(&mut ws, late.clone()).await;
    timeout(Duration::from_secs(2), async {
        while f.app.lock().live.play.lock().unwrap().is_empty() {
            tokio::task::yield_now().await
        }
    })
    .await
    .unwrap();
    {
        let mut i = f.app.lock();
        i.live.configure(false, Scene::Speaker);
        i.live.configure(true, Scene::Speaker);
    }
    emit(&mut ws, late).await;
    f.send();
    receive(&mut ws).await;
    emit(&mut ws,json!({"type":"response.output.delta","kind":"listen","response_id":"s_resp_2","metrics":{"kv_cache_length":330}})).await;
    timeout(Duration::from_secs(2), async {
        while f.app.lock().live.metrics.kv_cache_length != Some(330) {
            tokio::task::yield_now().await
        }
    })
    .await
    .unwrap();
    assert!(f.app.lock().live.play.lock().unwrap().is_empty());
}

use crate::{
    bar,
    capture::{self, Choice, Frame},
    speech, vault,
};
use flow_core::{Event, Mode, Scope, Stamp, Timeline};
use flow_transport::Connection;
use serde::Serialize;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{mpsc, watch};
use zeroize::Zeroizing;
type Job = tauri::async_runtime::JoinHandle<()>;
type Packet = Stamp;
pub struct App {
    pub handle: AppHandle,
    state: Mutex<Inner>,
}
pub struct Inner {
    pub clock: Timeline,
    pub hotkey: bool,
    pub exclude: bool,
    pub raw: bool,
    pub status: String,
    pub bar: isize,
    history: VecDeque<String>,
    count: u64,
    link: Option<Arc<Connection>>,
    login_id: u64,
    drawer: bool,
    default_replies: bool,
    video: Option<watch::Receiver<Option<Frame>>>,
    events: Option<mpsc::Sender<Packet>>,
    jobs: Vec<Job>,
    voice: Option<Job>,
}
#[derive(Serialize, Clone)]
pub struct View {
    pub mode: Mode,
    pub mic: bool,
    pub replies: bool,
    pub ready: bool,
    pub scope: String,
    pub connected: bool,
    pub configured: bool,
    pub services: [bool; 4],
    pub status: String,
    pub history: Vec<String>,
    pub count: u64,
    pub default_replies: bool,
}
impl Inner {
    fn new(pref: bool) -> Self {
        Self {
            clock: Timeline::default(),
            hotkey: false,
            exclude: false,
            raw: false,
            status: "等待连接".into(),
            bar: 0,
            history: VecDeque::new(),
            count: 0,
            link: None,
            login_id: 0,
            drawer: false,
            default_replies: pref,
            video: None,
            events: None,
            jobs: vec![],
            voice: None,
        }
    }
    pub fn notice(&mut self, text: impl Into<String>) {
        let text = text.into();
        if self.status == text {
            return;
        }
        self.status = text.clone();
        self.history.push_front(text);
        self.history.truncate(12);
        bar::redraw(self.bar);
    }
    fn stop_voice(&mut self) {
        if let Some(job) = self.voice.take() {
            job.abort()
        }
    }
    fn stop_media(&mut self) {
        self.stop_voice();
        for job in self.jobs.drain(..) {
            job.abort()
        }
        self.video = None;
        self.events = None;
        self.count = 0;
    }
    fn stop(&mut self, msg: &str) {
        self.clock.stop();
        self.stop_media();
        self.history.clear();
        self.notice(msg)
    }
    fn view(&self) -> View {
        View {
            mode: self.clock.mode,
            mic: self.clock.mic,
            replies: self.clock.replies,
            ready: self.hotkey && self.exclude && self.raw,
            scope: match self.clock.scope {
                Scope::Monitor(0) => "primary".into(),
                Scope::Monitor(n) => format!("m{n}"),
                Scope::Window { hwnd, pid } => format!("w{hwnd}-{pid}"),
            },
            connected: self.link.as_ref().is_some_and(|c| c.alive()),
            configured: flow_transport::endpoint().is_some(),
            services: self.link.as_ref().map_or([false; 4], |c| c.healthy),
            status: self.status.clone(),
            history: self.history.iter().cloned().collect(),
            count: self.count,
            default_replies: self.default_replies,
        }
    }
}
impl App {
    pub fn lock(&self) -> MutexGuard<'_, Inner> {
        self.state.lock().unwrap()
    }
    pub fn view(&self) -> View {
        self.lock().view()
    }
    pub fn stop(&self, msg: &str) {
        self.lock().stop(msg)
    }
    pub fn active(&self, s: u64) -> bool {
        let i = self.lock();
        i.clock.mode == Mode::Flow && i.clock.stamp().session == s
    }
    pub fn frame(&self, s: u64) -> Option<Stamp> {
        let mut i = self.lock();
        if i.clock.stamp().session != s {
            return None;
        }
        i.count += 1;
        let n = i.count;
        i.clock.record(Event::Frame(n))
    }
    pub fn capture_failed(&self, s: u64) {
        let mut i = self.lock();
        if i.clock.stamp().session == s {
            i.stop("采集已中止，请重新选择来源")
        }
    }
    pub fn panel(&self, tab: &str) {
        if let Some(w) = self.handle.get_webview_window("main") {
            let passive = tab == "history";
            let compact = passive || tab == "type";
            let toggle = {
                let mut i = self.lock();
                i.clock.invalidate();
                let toggle = passive && i.drawer;
                i.drawer = passive;
                toggle
            };
            let visible = w.is_visible().unwrap_or(false);
            if visible {
                let _ = w.hide();
            }
            if visible && toggle {
                self.lock().drawer = false;
                return;
            }
            let _ = w.set_decorations(!compact);
            let _ = w.set_focusable(!passive);
            let _ = w.set_always_on_top(compact);
            let (width, height) = match tab {
                "type" => (516., 95.),
                "history" => (516., 294.),
                _ => (460., 575.),
            };
            let _ = w.set_size(tauri::LogicalSize::new(width, height));
            if compact {
                if let Ok(Some(m)) = w.primary_monitor() {
                    let scale = m.scale_factor();
                    let x = m.position().x + (m.size().width as i32 - (width * scale) as i32) / 2;
                    let y = m.position().y + (70. * scale) as i32;
                    let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
                }
            } else {
                let _ = w.center();
            }
            let _ = w.emit("panel", tab);
            if passive {
                if let Ok(h) = w.hwnd() {
                    bar::show_no_activate(h.0 as isize)
                }
            } else {
                let _ = w.show();
                let _ = w.set_focus();
            }
        }
    }
    pub fn takeover(&self) {
        let mut i = self.lock();
        if i.clock.mode == Mode::Flow {
            i.clock.record(Event::Takeover);
        }
    }
    pub fn toggle(self: &Arc<Self>) {
        let mut i = self.lock();
        if i.clock.mode == Mode::Flow {
            i.stop("已停止共享");
            return;
        }
        let ready = i.hotkey && i.raw;
        let excluded = i.exclude;
        if !i.link.as_ref().is_some_and(|c| c.alive()) {
            drop(i);
            self.panel("settings");
            return;
        }
        if !i.clock.start(ready, excluded) {
            i.notice("F8、接管或隐身不可用");
            return;
        }
        self.begin(&mut i)
    }
    fn begin(self: &Arc<Self>, i: &mut Inner) {
        let Some(link) = i.link.clone() else { return };
        let session = i.clock.stamp().session;
        let (tx, rx) = watch::channel(None);
        let (send, mut input) = mpsc::channel::<Packet>(4);
        i.events = Some(send);
        capture::start(i.clock.scope, session, Arc::downgrade(self), tx);
        i.video = Some(rx.clone());
        let mut video = rx.clone();
        let app = self.clone();
        let owl = link.clone();
        i.jobs.push(tauri::async_runtime::spawn(async move {
            let mut key = Vec::new();
            let mut last = std::time::Instant::now();
            while video.changed().await.is_ok() {
                let Some(f) = video.borrow_and_update().clone() else {
                    key.clear();
                    continue;
                };
                if !app.active(session) {
                    break;
                }
                let diff = f
                    .key
                    .iter()
                    .zip(&key)
                    .filter(|(a, b)| a != b)
                    .take(12)
                    .count();
                if key.len() == f.key.len() && diff < 12 && last.elapsed() < Duration::from_secs(6)
                {
                    continue;
                }
                key = f.key;
                last = std::time::Instant::now();
                let out = owl.vision(&f.jpeg, None).await;
                {
                    let mut i = app.lock();
                    if !i.clock.active(f.at) {
                        break;
                    }
                    if i.clock.stamp().ms.saturating_sub(f.at.ms) < 4500 {
                        match out {
                            Ok(text) => i.notice(format!("观察 · {text}")),
                            Err(e) => i.notice(e),
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }));
        let app = self.clone();
        i.jobs.push(tauri::async_runtime::spawn(async move {
            while let Some(stamp) = input.recv().await {
                // Coalesce speech and typing from the same short turn; never promote screen text to intent.
                tokio::time::sleep(Duration::from_millis(180)).await;
                let Some(f) = rx.borrow().clone() else {
                    continue;
                };
                let query = {
                    let i = app.lock();
                    if !i.clock.same_turn(stamp)
                        || !i.clock.active(f.at)
                        || i.clock.stamp().ms.saturating_sub(f.at.ms) > 2500
                    {
                        continue;
                    }
                    let Some(query) = i.clock.question(stamp) else {
                        continue;
                    };
                    query
                };
                let answer = link.vision(&f.jpeg, Some(&query)).await;
                let mut i = app.lock();
                if i.clock.same_turn(stamp) {
                    match answer {
                        Ok(t) => i.notice(format!("分析 · {t}")),
                        Err(e) => i.notice(e),
                    }
                }
            }
        }));
        self.restart_audio(i);
        i.notice("持续观察中 · 仅分析")
    }
    fn restart_audio(self: &Arc<Self>, i: &mut Inner) {
        i.stop_voice();
        if i.clock.mode == Mode::Flow && i.clock.mic {
            if let (Some(link), Some(video)) = (i.link.clone(), i.video.clone()) {
                i.voice = Some(tauri::async_runtime::spawn(speech::run(
                    self.clone(),
                    link,
                    i.clock.stamp().session,
                    video,
                    i.clock.replies,
                )));
            }
        }
    }
    pub fn audio(self: &Arc<Self>, mic: bool) {
        let mut i = self.lock();
        if mic {
            let next = !i.clock.mic;
            i.clock.microphone(next)
        } else {
            i.clock.replies = !i.clock.replies;
            let mic = i.clock.mic;
            i.clock.microphone(mic)
        }
        self.restart_audio(&mut i);
        bar::redraw(i.bar)
    }
    pub fn submit(&self, text: String, source: Option<Stamp>) -> Result<(), &'static str> {
        let mut i = self.lock();
        if source.is_some_and(|s| !i.clock.same_utterance(s)) {
            return Err("语音指令已失效");
        }
        let event = if source.is_some() {
            Event::Transcript(text)
        } else {
            Event::Typed(text)
        };
        let stamp = i.clock.record(event).ok_or("请开启 Flow 并输入单行文字")?;
        i.events
            .as_ref()
            .ok_or("未连接")?
            .try_send(stamp)
            .map_err(|_| "请稍后再试")?;
        i.notice("正在结合画面分析");
        Ok(())
    }
}
#[tauri::command]
fn snapshot(state: tauri::State<'_, Arc<App>>) -> View {
    state.view()
}
#[tauri::command]
fn sources() -> Vec<Choice> {
    capture::choices()
}
#[tauri::command]
fn select_source(state: tauri::State<'_, Arc<App>>, id: String) -> Result<(), &'static str> {
    let scope = capture::choices()
        .into_iter()
        .find(|v| v.id == id)
        .ok_or("窗口已关闭")?
        .scope;
    let mut i = state.lock();
    if scope != i.clock.scope {
        i.clock.select(scope);
        i.stop_media();
        i.history.clear();
        if i.clock.mode == Mode::Flow {
            state.begin(&mut i)
        } else {
            bar::redraw(i.bar)
        }
    }
    Ok(())
}
#[tauri::command]
fn type_line(state: tauri::State<'_, Arc<App>>, text: String) -> Result<(), &'static str> {
    state.submit(text, None)
}
#[tauri::command]
fn dismiss(window: tauri::WebviewWindow) {
    let _ = window.hide();
}
#[tauri::command]
fn preference(state: tauri::State<'_, Arc<App>>, enabled: bool) -> Result<(), &'static str> {
    let dir = state
        .handle
        .path()
        .app_config_dir()
        .map_err(|_| "设置目录不可用")?;
    std::fs::create_dir_all(&dir)
        .and_then(|_| std::fs::write(dir.join("reply"), if enabled { b"1" } else { b"0" }))
        .map_err(|_| "设置无法保存")?;
    state.lock().default_replies = enabled;
    Ok(())
}
#[tauri::command]
fn control(state: tauri::State<'_, Arc<App>>, action: String) {
    match action.as_str() {
        "flow" => state.inner().toggle(),
        "mic" => state.inner().audio(true),
        "reply" => state.inner().audio(false),
        "stop" => state.stop("F8 · 已急停"),
        "logout" | "quit" => {
            let mut i = state.lock();
            i.stop("已断开");
            i.login_id += 1;
            i.link = None;
            drop(i);
            if action == "quit" {
                state.handle.exit(0)
            }
        }
        _ => {}
    }
}
#[tauri::command]
fn forget(user: String) -> bool {
    flow_transport::valid_user(&user) && vault::forget(&user)
}
#[tauri::command]
async fn login(
    state: tauri::State<'_, Arc<App>>,
    user: String,
    password: String,
    remember: bool,
) -> Result<(), &'static str> {
    let mut secret = Zeroizing::new(password);
    if !flow_transport::valid_user(&user) {
        return Err("用户名格式不正确");
    }
    if secret.is_empty() && remember {
        secret = vault::read(&user).ok_or("没有已保存的密码")?
    }
    let id = {
        let mut i = state.lock();
        if i.clock.mode != Mode::Waiting || i.link.is_some() {
            return Err("请先断开连接");
        }
        i.login_id += 1;
        i.login_id
    };
    let link = Connection::login(user.clone(), secret.clone()).await?;

    let mut i = state.lock();
    if id != i.login_id {
        return Err("已取消登录");
    }
    let saved = !remember || vault::save(&user, &secret);
    i.link = Some(Arc::new(link));
    i.notice(if saved {
        "已连接 · 点击 Flow 共享"
    } else {
        "已连接 · 保存密码失败"
    });
    Ok(())
}
pub fn launch() {
    bar::dpi();
    tauri::Builder::default()
        .setup(|a| {
            let pref = a
                .path()
                .app_config_dir()
                .ok()
                .and_then(|p| std::fs::read(p.join("reply")).ok())
                .as_deref()
                != Some(b"0");
            let mut state = Inner::new(pref);
            state.clock.replies = pref;
            let app = Arc::new(App {
                handle: a.handle().clone(),
                state: Mutex::new(state),
            });
            a.manage(app.clone());
            let panel = a.get_webview_window("main").unwrap();
            panel.set_content_protected(true)?;
            bar::install(app.clone())?;
            panel.show()?;
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    let mut i = app.lock();
                    if i.link.as_ref().is_some_and(|l| !l.alive()) {
                        i.stop("SSH 已断开，需重新连接");
                        i.link = None;
                    }
                }
            });
            Ok(())
        })
        .on_window_event(|w, e| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = e {
                api.prevent_close();
                let _ = w.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            snapshot,
            sources,
            select_source,
            control,
            preference,
            type_line,
            login,
            forget,
            dismiss
        ])
        .run(tauri::generate_context!())
        .expect("desktop initialization failed");
}

use crate::{
    bar,
    capture::{self, Choice, Frame},
    speech, vault,
};
use crate::{driver, native_input};
use flow_core::{Event, Mode, Scope, Stamp, Timeline};
use flow_core::{
    echo::{Diagnostics, Scene},
    lifecycle::Exit,
    live::{LEGACY_CTX, Metrics, Voice, rollover_at},
    session::{SessionManager, Source},
};
pub use flow_transport::Connection;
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
type Packet = (Stamp, u64);
pub struct App {
    pub handle: AppHandle,
    state: Mutex<Inner>,
    pub priority: tokio::sync::Notify,
    pub exit: Exit,
}
pub struct Inner {
    pub clock: Timeline,
    pub memory: SessionManager,
    pub live: Voice,
    network: Option<Job>,
    pub hotkey: bool,
    pub exclude: bool,
    pub raw: bool,
    pub status: String,
    pub bar: isize,
    pub automation: bool,
    pub busy: bool,
    pub review: Option<driver::Review>,
    pub scene: Scene,
    pub diag: Diagnostics,
    host: String,
    workers: Vec<std::thread::JoinHandle<()>>,
    history: VecDeque<String>,
    count: u64,
    link: Option<Arc<Connection>>,
    login_id: u64,
    drawer: bool,
    default_replies: bool,
    pub video: Option<watch::Receiver<Option<Frame>>>,
    events: Option<mpsc::Sender<Packet>>,
    jobs: Vec<Job>,
    voice: Option<Job>,
}
#[derive(Serialize, Clone)]
pub struct View {
    pub mode: Mode,
    pub memory_id: u64,
    pub turns: usize,
    pub goal: String,
    pub metrics: Metrics,
    pub mini_ctx: u64,
    pub ctx_configured: bool,
    pub rollover_at: u64,
    pub owl_ctx: Option<u64>,
    pub mic: bool,
    pub replies: bool,
    pub ready: bool,
    pub hotkey: bool,
    pub scope: String,
    pub connected: bool,
    pub configured: bool,
    pub flow_session: u64,
    pub skip_review: bool,
    pub services: [bool; 4],
    pub status: String,
    pub history: Vec<String>,
    pub count: u64,
    pub default_replies: bool,
    pub automation: bool,
    pub busy: bool,
    pub scene: Scene,
    pub diag: Diagnostics,
    #[serde(skip)]
    pub review: Option<(u64, String)>,
}
impl Inner {
    fn new(pref: bool) -> Self {
        Self {
            clock: Timeline::default(),
            memory: Default::default(),
            live: Default::default(),
            network: None,
            hotkey: false,
            exclude: false,
            raw: false,
            status: "等待连接".into(),
            bar: 0,
            automation: true,
            busy: false,
            review: None,
            scene: Scene::Auto,
            diag: Diagnostics::default(),
            workers: vec![],
            host: String::new(),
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
    pub fn clear_review(&mut self) {
        native_input::reviewing(false);
        if self.review.take().is_some() {
            bar::redraw(self.bar)
        }
    }
    fn stop_voice(&mut self) {
        self.diag = Diagnostics::default();
        if let Some(job) = self.voice.take() {
            job.abort()
        }
    }
    fn stop_media(&mut self) {
        self.stop_visual();
        self.stop_voice();
        if let Some(task) = self.network.take() {
            task.abort()
        }
        self.live.silence();
        self.live = Voice::default();
        self.memory.reset();
    }
    fn stop_visual(&mut self) {
        self.memory.cancel("切换来源，已中止");
        self.clear_review();
        self.busy = false;
        native_input::cancel();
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
        let configured = self.link.as_ref().and_then(|link| link.mini_ctx);
        let mini_ctx = configured.unwrap_or(LEGACY_CTX);
        View {
            mini_ctx,
            ctx_configured: configured.is_some(),
            rollover_at: rollover_at(mini_ctx),
            owl_ctx: self.link.as_ref().and_then(|link| link.owl_ctx),
            mode: self.clock.mode,
            memory_id: self.memory.id(),
            turns: self.memory.count(),
            goal: self.memory.ledger.goal.clone(),
            metrics: self.live.diagnostics(),
            mic: self.clock.mic,
            replies: self.clock.replies,
            hotkey: self.hotkey,
            ready: self.hotkey && self.exclude && self.raw,
            scope: match self.clock.scope {
                Scope::Monitor(0) => "primary".into(),
                Scope::Monitor(n) => format!("m{n}"),
                Scope::Window { hwnd, pid } => format!("w{hwnd}-{pid}"),
            },
            connected: self.link.as_ref().is_some_and(|c| c.alive()),
            configured: !self.host.is_empty(),
            scene: self.scene,
            diag: self.diag,
            automation: self.automation,
            busy: self.busy,
            review: self.review.as_ref().map(|r| (r.id, r.label.clone())),
            flow_session: self.clock.stamp().session,
            skip_review: self.clock.skip_review(),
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
    pub fn confirm(&self, id: u64, accept: bool) {
        let mut i = self.lock();
        if i.review.as_ref().is_some_and(|r| r.id == id) {
            native_input::reviewing(false);
            if !accept {
                i.memory.cancel("用户拒绝，未执行");
            }
            if let Some(r) = i.review.take()
                && accept
            {
                let _ = r
                    .accept
                    .send(flow_core::guard::Consent::from_local_confirmation(
                        &r.proposal,
                    ));
            }
            bar::redraw(i.bar);
        }
    }
    pub fn quit(self: &Arc<Self>) {
        if !self.exit.start() {
            return;
        }
        native_input::cancel();
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(6));
            std::process::exit(0)
        });
        let (bar, workers, mut jobs, voice, link) = {
            let mut i = self.lock();
            i.clock.stop();
            i.live.silence();
            if let Some(j) = i.network.take() {
                i.jobs.push(j)
            }
            i.clear_review();
            i.login_id += 1;
            i.video = None;
            i.events = None;
            (
                i.bar,
                std::mem::take(&mut i.workers),
                std::mem::take(&mut i.jobs),
                i.voice.take(),
                i.link.take(),
            )
        };
        let app = self.clone();
        tauri::async_runtime::spawn(async move {
            use tokio::time::timeout;
            let wait = Duration::from_millis(850);
            app.exit
                .finish(
                    async {
                        let (done, ack) = tokio::sync::oneshot::channel();
                        let _ = app.handle.run_on_main_thread(move || {
                            bar::uninstall(bar);
                            let _ = done.send(());
                        });
                        let _ = timeout(wait, ack).await;
                    },
                    async {
                        for j in &jobs {
                            j.abort()
                        }
                        if let Some(mut v) = voice
                            && timeout(wait, &mut v).await.is_err()
                        {
                            v.abort();
                            jobs.push(v)
                        }
                        let _ = timeout(wait, async {
                            for j in jobs {
                                let _ = j.await;
                            }
                            let _ = tokio::task::spawn_blocking(move || {
                                for w in workers {
                                    let _ = w.join();
                                }
                            })
                            .await;
                        })
                        .await;
                    },
                    async {
                        if let Some(link) = link {
                            link.disconnect().await
                        }
                    },
                    async {
                        let (done, ack) = tokio::sync::oneshot::channel();
                        let handle = app.handle.clone();
                        let _ = app.handle.run_on_main_thread(move || {
                            bar::destroy(bar);
                            for w in handle.webview_windows().values() {
                                let _ = w.destroy();
                            }
                            let _ = done.send(());
                        });
                        let _ = timeout(wait, ack).await;
                    },
                    || {
                        app.handle.exit(0);
                    },
                )
                .await;
        });
    }
    pub fn takeover(&self) {
        native_input::cancel();
        let mut i = self.lock();
        if i.clock.mode == Mode::Flow {
            i.memory.cancel("用户接管，已中止");
            i.clock.record(Event::Takeover);
        }
    }
    pub fn toggle(self: &Arc<Self>) {
        if self.exit.closing() {
            return;
        }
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
        i.workers.retain(|w| !w.is_finished());
        i.workers.push(capture::start(
            i.clock.scope,
            session,
            Arc::downgrade(self),
            tx,
        ));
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
                if app.lock().busy {continue;}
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
                let out=tokio::select!{biased; _=app.priority.notified()=>continue,r=owl.vision(&f.jpeg,None)=>r};
                {
                    let mut i = app.lock();
                    if !i.clock.active(f.at) {
                        break;
                    }
                    if !i.busy && i.clock.stamp().ms.saturating_sub(f.at.ms) < 4500 {
                        match out {
                            Ok(text) => {
                                i.memory.screen(f.at,&text);
                                i.notice(format!("观察 · {text}"))
                            },
                            Err(e) => i.notice(e),
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }));
        let app = self.clone();
        i.jobs.push(tauri::async_runtime::spawn(async move {
            while let Some((stamp,serial)) = input.recv().await {
                // Coalesce speech and typing from the same short turn; never promote screen text to intent.
                tokio::time::sleep(Duration::from_millis(180)).await;
                if !app.lock().clock.same_turn(stamp) {continue;}
                if driver::handle(&app,&link,&rx,stamp,serial).await{continue}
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
                    i.memory.query(&query)
                };
                let answer=tokio::select!{
                    r=link.vision(&f.jpeg,Some(&query))=>r,
                    _=async{while app.lock().clock.same_turn(stamp){tokio::time::sleep(Duration::from_millis(40)).await}}=>continue
                };
                let mut i = app.lock();
                if i.clock.same_turn(stamp) {
                    match answer {
                        Ok(t) => {i.memory.answer(stamp,&t); i.notice(format!("分析 · {t}"))},
                        Err(e) => i.notice(e),
                    }
                }
            }
        }));

        i.notice(if i.automation {
            "持续观察 · 等待指令"
        } else {
            "持续观察 · 只读"
        })
    }
    fn set_microphone(self: &Arc<Self>, i: &mut Inner, on: bool) {
        if !on && (i.live.responding || !i.live.play.lock().unwrap().is_empty()) {
            i.memory.interrupt()
        }
        i.stop_voice();
        i.clock.microphone(on);
        i.live.configure(i.clock.replies, i.scene);
        let audio = i.live.microphone(on);
        if !on {
            return;
        }
        let Some(link) = i.link.clone() else { return };
        let id = i.memory.id();
        if let Some(rx) = audio {
            i.network = Some(tauri::async_runtime::spawn(crate::companion::run(
                self.clone(),
                link.clone(),
                id,
                rx,
            )));
        }
        i.voice = Some(tauri::async_runtime::spawn(speech::run(
            self.clone(),
            link,
            id,
            i.live.generation,
            i.live.play.clone(),
            i.live.scene.subscribe(),
        )));
    }
    pub fn audio(self: &Arc<Self>, mic: bool) {
        let mut i = self.lock();
        if mic {
            if i.clock.mode != Mode::Flow {
                return;
            }
            let on = !i.clock.mic;
            self.set_microphone(&mut i, on);
        } else {
            let replies = !i.clock.replies;
            i.clock.replies = replies;
            let scene = i.scene;
            if !replies && (i.live.responding || !i.live.play.lock().unwrap().is_empty()) {
                i.memory.interrupt()
            }
            i.live.configure(replies, scene);
        }
        bar::redraw(i.bar);
    }
    fn clear_memory(self: &Arc<Self>) {
        native_input::cancel();
        let mut i = self.lock();
        let mic = i.clock.mic;
        let scope = i.clock.scope;
        i.clock.set_skip_review(false);
        i.clock.select(scope);
        i.stop_media();
        i.history.clear();
        if i.clock.mode == Mode::Flow {
            self.begin(&mut i);
            if mic {
                self.set_microphone(&mut i, true)
            }
        }
        i.notice("新任务 · 已清空本机会话记忆");
    }
    pub fn submit(&self, text: String, source: Option<(Stamp, u64)>) -> Result<(), &'static str> {
        let mut i = self.lock();
        let serial = source.map_or_else(native_input::serial, |(_, serial)| serial);
        if source.is_some_and(|(s, _)| {
            serial != native_input::serial()
                || !i.clock.same_utterance(s)
                || !i.clock.current(s)
                || !i.clock.same_turn(s)
        }) {
            return Err("语音指令已失效");
        }
        let event = if source.is_some() {
            Event::Transcript(text.clone())
        } else {
            Event::Typed(text.clone())
        };
        let stamp = i.clock.record(event).ok_or("请开启 Flow 并输入单行文字")?;
        i.memory.cancel("指令已更新，旧任务中止");
        i.memory.record(
            stamp,
            if source.is_some() {
                Source::Paraformer
            } else {
                Source::Typed
            },
            &text,
        );
        i.events
            .as_ref()
            .ok_or("未连接")?
            .try_send((stamp, serial))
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
        i.stop_visual();
        let stamp = i.clock.stamp();
        i.memory.screen(stamp, "切换共享来源");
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
    if let Some(w) = state.handle.get_webview_window("main") {
        w.hide().map_err(|_| "无法关闭输入框")?;
    }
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
fn settings(state: tauri::State<'_, Arc<App>>, automation: bool, scene: Scene) {
    let mut i = state.lock();
    native_input::cancel();
    i.clock.invalidate();
    i.clear_review();
    i.automation = automation;
    if !automation {
        i.clock.set_skip_review(false);
    }
    if i.scene != scene {
        i.scene = scene;
        let replies = i.clock.replies;
        i.live.configure(replies, scene);
    }
    i.notice(if automation {
        "已允许执行 · 需明确指令"
    } else {
        "只读观察 · 不执行操作"
    });
}
#[tauri::command]
fn temporary_review_mode(
    state: tauri::State<'_, Arc<App>>,
    enabled: bool,
    session: u64,
) -> Result<(), &'static str> {
    let mut i = state.lock();
    if i.clock.stamp().session != session || i.clock.mode != Mode::Flow || !i.automation {
        return Err("请先开启 Flow 和电脑操作");
    }
    if enabled && (i.busy || i.review.is_some() || !i.hotkey || !i.raw || !i.exclude) {
        return Err("请在操作结束且接管保护就绪后开启");
    }
    native_input::cancel();
    i.clear_review();
    i.clock.set_skip_review(enabled);
    i.notice(if enabled {
        "本轮免确认 · F8 急停"
    } else {
        "已恢复人工确认"
    });
    Ok(())
}
#[tauri::command]
fn control(state: tauri::State<'_, Arc<App>>, action: String) {
    match action.as_str() {
        "flow" => state.inner().toggle(),
        "mic" => state.inner().audio(true),
        "reply" => state.inner().audio(false),
        "stop" => state.stop("F8 · 已急停"),
        "quit" => state.inner().quit(),
        "clear_memory" => state.inner().clear_memory(),
        "logout" => {
            let mut i = state.lock();
            i.stop("已断开");
            i.login_id += 1;
            i.link = None;
        }
        _ => {}
    }
}
#[tauri::command]
fn forget(state: tauri::State<'_, Arc<App>>, user: String) -> bool {
    flow_transport::valid_user(&user) && vault::forget(&state.lock().host, &user)
}
#[tauri::command]
async fn login(
    state: tauri::State<'_, Arc<App>>,
    host: String,
    user: String,
    password: String,
    remember: bool,
) -> Result<(), &'static str> {
    let mut secret = Zeroizing::new(password);
    let host = if host.trim().is_empty() {
        state.lock().host.clone()
    } else {
        host.trim().to_ascii_lowercase()
    };
    if !flow_transport::valid_dns(&host) {
        return Err("请输入 SSH 主机名，不含端口");
    }
    if !flow_transport::valid_user(&user) {
        return Err("用户名格式不正确");
    }
    if secret.is_empty() && remember {
        secret = vault::read(&host, &user).ok_or("没有已保存的密码")?
    }
    let id = {
        let mut i = state.lock();
        if i.clock.mode != Mode::Waiting || i.link.is_some() {
            return Err("请先断开连接");
        }
        i.login_id += 1;
        i.login_id
    };
    let link = Connection::login(&host, user.clone(), secret.clone()).await?;

    let mut i = state.lock();
    if id != i.login_id {
        return Err("已取消登录");
    }
    let saved = !remember || vault::save(&host, &user, &secret);
    if state.exit.closing() {
        return Err("正在退出");
    }
    if let Ok(d) = state.handle.path().app_config_dir() {
        let _ = std::fs::create_dir_all(&d).and_then(|_| std::fs::write(d.join("host"), &host));
    }
    i.host = host;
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
            state.host = a
                .path()
                .app_config_dir()
                .ok()
                .and_then(|d| std::fs::read_to_string(d.join("host")).ok())
                .filter(|v| flow_transport::valid_dns(v))
                .unwrap_or_default();
            let app = Arc::new(App {
                handle: a.handle().clone(),
                state: Mutex::new(state),
                priority: Default::default(),
                exit: Default::default(),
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
            if w.state::<Arc<App>>().exit.closing() {
                return;
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = e {
                api.prevent_close();
                let _ = w.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            snapshot,
            settings,
            temporary_review_mode,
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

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
    pub selected_instance: Option<u64>,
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
    saved_host: Option<std::path::PathBuf>,
    workers: Vec<std::thread::JoinHandle<()>>,
    history: VecDeque<String>,
    count: u64,
    link: Option<Arc<Connection>>,
    login_id: u64,
    drawer: bool,
    duplex: bool,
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
    pub planner_ctx: Option<u64>,
    pub owl_ctx: Option<u64>,
    pub mic: bool,
    pub replies: bool,
    pub ready: bool,
    pub hotkey: bool,
    pub scope: String,
    pub window_bound: bool,
    pub connected: bool,
    pub local: bool,
    pub configured: bool,
    pub flow_session: u64,
    pub skip_review: bool,
    pub services: [bool; 4],
    pub status: String,
    pub history: Vec<String>,
    pub count: u64,
    pub duplex: bool,
    pub transcript: String,
    pub asr_pending: usize,
    pub automation: bool,
    pub busy: bool,
    pub scene: Scene,
    pub diag: Diagnostics,
    #[serde(skip)]
    pub review: Option<(u64, String)>,
}
impl Inner {
    fn new() -> Self {
        Self {
            clock: Timeline::default(),
            selected_instance: None,
            memory: Default::default(),
            live: Default::default(),
            network: None,
            hotkey: false,
            exclude: false,
            raw: false,
            status: "请选择练习窗口".into(),
            bar: 0,
            automation: true,
            busy: false,
            review: None,
            scene: Scene::Auto,
            diag: Diagnostics::default(),
            workers: vec![],
            host: String::new(),
            saved_host: None,
            history: VecDeque::new(),
            count: 0,
            link: None,
            login_id: 0,
            drawer: false,
            duplex: false,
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
    /// A valid transcript can be displayed without becoming an instruction
    /// or a question for the workstation's vision model.
    pub(crate) fn record_speech(&mut self, stamp: Stamp, serial: u64, text: &str) -> bool {
        if !self.clock.same_utterance(stamp) || !self.clock.same_turn(stamp) {
            return false;
        }
        // Only submit() may promote a result into shared task memory.
        self.memory.preview_transcript(stamp, text);
        if !self.automation && !self.duplex {
            self.notice("已转写 · 请在控制面板查看");
            return false;
        }
        if !self.clock.current(stamp) || serial != native_input::serial() {
            self.notice("已接管 · 仅保留识别结果");
            return false;
        }
        true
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
        self.clock.replies = false;
        self.duplex = false;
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
            planner_ctx: self.link.as_ref().and_then(|link| link.planner_ctx),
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
            window_bound: self.selected_instance.is_some(),
            scope: match self.clock.scope {
                Scope::Monitor(0) => "primary".into(),
                Scope::Monitor(n) => format!("m{n}"),
                Scope::Window { hwnd, pid } => format!("w{hwnd}-{pid}"),
            },
            connected: self.link.as_ref().is_some_and(|c| c.alive()),
            local: self.link.is_none(),
            configured: !self.host.is_empty() || self.saved_host.is_some(),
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
            duplex: self.duplex,
            transcript: self.memory.last_transcript().chars().take(160).collect(),
            asr_pending: self.live.pending_asr,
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
            i.stop("已停止 Flow");
            return;
        }
        if let Err(reason) = self.start(&mut i) {
            i.notice(reason);
            let select = i.link.is_none() && i.selected_instance.is_none();
            drop(i);
            if select {
                self.panel("sources");
            }
        }
    }
    fn start(self: &Arc<Self>, i: &mut Inner) -> Result<(), &'static str> {
        if self.exit.closing() || i.clock.mode != Mode::Waiting {
            return Err("会话已变化，请重试");
        }
        let ready = i.hotkey && i.raw;
        let excluded = i.exclude;
        if i.link.as_ref().is_some_and(|c| !c.alive()) {
            i.stop("SSH 已断开，请重新连接");
            i.link = None;
            return Err("SSH 已断开，请重新连接");
        }
        if (i.link.is_none() || matches!(i.clock.scope, Scope::Window { .. }))
            && (i.selected_instance.is_none()
                || native_input::window_start(i.clock.scope) != i.selected_instance)
        {
            i.selected_instance = None;
            return Err("请先选择一个可用的窗口");
        }
        if !i.clock.start(ready, excluded) {
            return Err("F8、接管或隐身不可用");
        }
        i.login_id += 1;
        self.begin(i);
        Ok(())
    }
    fn begin(self: &Arc<Self>, i: &mut Inner) {
        let (send, mut input) = mpsc::channel::<Packet>(4);
        i.events = Some(send);
        let Some(link) = i.link.clone() else {
            // No WGC, network, or background observation in local mode.
            let app = self.clone();
            i.jobs.push(tauri::async_runtime::spawn(async move {
                while let Some((stamp, serial)) = input.recv().await {
                    tokio::time::sleep(Duration::from_millis(90)).await;
                    if app.lock().clock.same_turn(stamp) {
                        driver::handle(&app, None, stamp, serial).await;
                    }
                }
            }));
            i.notice(if i.automation {
                "本机 · 等待指令"
            } else {
                "本机 · 操作已关闭"
            });
            return;
        };
        let session = i.clock.stamp().session;
        let (tx, rx) = watch::channel(None);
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
                if driver::handle(&app,Some((&link,&rx)),stamp,serial).await{continue}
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
        let backend = match i.link.clone() {
            Some(link) if i.duplex => {
                i.live.configure(i.clock.replies, i.scene);
                if let Some(rx) = i.live.microphone(on) {
                    i.network = Some(tauri::async_runtime::spawn(crate::companion::run(
                        self.clone(),
                        link.clone(),
                        i.memory.id(),
                        rx,
                    )));
                }
                speech::Backend::Duplex(link)
            }
            other => {
                i.live.recognition_only(on);
                other.map_or(speech::Backend::Windows, speech::Backend::Paraformer)
            }
        };
        if !on {
            i.notice("麦克风已关闭");
            return;
        }
        i.notice(match &backend {
            speech::Backend::Windows => "正在听 · Windows 本机识别",
            speech::Backend::Paraformer(_) => "正在听 · 仅 Paraformer 识别",
            speech::Backend::Duplex(_) => "正在听 · 陪看已启用",
        });
        i.voice = Some(tauri::async_runtime::spawn(speech::run(
            self.clone(),
            backend,
            i.memory.id(),
            i.live.generation,
            i.live.play.clone(),
            i.live.scene.subscribe(),
        )));
    }
    // Only the native bar may request a toggle. IPC callers must supply an
    // explicit state and the session that showed them the control.
    pub fn audio(self: &Arc<Self>, mic: bool) {
        if let Err(e) = self.change_audio(mic, None) {
            self.lock().notice(e);
        }
    }
    fn change_audio(
        self: &Arc<Self>,
        mic: bool,
        request: Option<(u64, bool)>,
    ) -> Result<(), &'static str> {
        let mut i = self.lock();
        if i.clock.mode != Mode::Flow || self.exit.closing() {
            return Err("请先开启 Flow");
        }
        let was = if mic { i.clock.mic } else { i.clock.replies };
        let next = match request {
            Some((session, _)) if session != i.clock.stamp().session => {
                return Err("会话已变化，请重新确认");
            }
            Some((_, enabled)) => enabled,
            None => !was,
        };
        if next == was {
            return Ok(());
        }
        if mic {
            native_input::cancel();
            i.clear_review();
            i.memory.cancel("切换麦克风，已中止");
            self.set_microphone(&mut i, next);
        } else {
            if !i.duplex {
                return Err("仅语音识别 · 不播放回答");
            }
            i.clock.replies = next;
            let scene = i.scene;
            if !next && (i.live.responding || !i.live.play.lock().unwrap().is_empty()) {
                i.memory.interrupt()
            }
            i.live.configure(next, scene);
        }
        bar::redraw(i.bar);
        Ok(())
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
    pub fn submit(
        &self,
        text: String,
        source: Option<(Stamp, u64)>,
        session: u64,
    ) -> Result<(), &'static str> {
        let mut i = self.lock();
        if i.clock.stamp().session != session || i.clock.mode != Mode::Flow {
            return Err("会话已变化，未提交指令");
        }
        if flow_core::local::credential(&text) {
            return Err(flow_core::local::PASSWORD);
        }
        if !i.automation && i.link.is_none() {
            return Err("请先在控制中开启电脑操作");
        }
        if source.is_none() && i.link.is_none() && i.live.speaking {
            return Err("正在听语音，请等本段结束后再发文字指令");
        }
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
        let origin = match (source, i.link.is_some()) {
            (None, _) => Source::Typed,
            (Some(_), true) => Source::Paraformer,
            (Some(_), false) => Source::WindowsSpeech,
        };
        i.memory.record(stamp, origin, &text);
        i.events
            .as_ref()
            .ok_or("未连接")?
            .try_send((stamp, serial))
            .map_err(|_| "请稍后再试")?;
        let local = i.link.is_none();
        i.notice(if local {
            "正在解析本机指令"
        } else {
            "正在结合画面分析"
        });
        Ok(())
    }
}
#[tauri::command]
fn snapshot(state: tauri::State<'_, Arc<App>>) -> View {
    state.view()
}
#[tauri::command]
fn start_flow(
    state: tauri::State<'_, Arc<App>>,
    session: u64,
    local: bool,
) -> Result<(), &'static str> {
    let mut i = state.lock();
    if i.clock.stamp().session != session || local != i.link.is_none() {
        return Err("模式或窗口已变化，请重新确认");
    }
    state.inner().start(&mut i)
}
#[tauri::command]
fn practice(state: tauri::State<'_, Arc<App>>) -> Result<(), &'static str> {
    use std::io::Write;
    use windows::{
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        core::{HSTRING, w},
    };
    const HTML: &[u8] = include_bytes!("../../../../docs/practice.html");
    const ERR: &str = "无法打开练习页，可直接打开 docs/practice.html";
    if state.lock().clock.mode != Mode::Waiting {
        return Err("请先停止 Flow 再打开练习页");
    }
    let dir = state.handle.path().app_cache_dir().map_err(|_| ERR)?;
    std::fs::create_dir_all(&dir).map_err(|_| ERR)?;
    // No URL, file name, command line or script is accepted from the webview.
    use std::hash::{DefaultHasher, Hasher};
    let mut version = DefaultHasher::new();
    version.write(HTML);
    let file = dir.join(format!("Flowdive-practice-{:016x}.html", version.finish()));
    match std::fs::File::create_new(&file) {
        Ok(mut f) => f.write_all(HTML).map_err(|_| ERR)?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let info = std::fs::symlink_metadata(&file).map_err(|_| ERR)?;
            if !info.is_file()
                || info.len() != HTML.len() as u64
                || std::fs::read(&file).map_err(|_| ERR)? != HTML
            {
                return Err(ERR);
            }
        }
        _ => return Err(ERR),
    }
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(file.as_os_str()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        return Err(ERR);
    }
    Ok(())
}
#[tauri::command]
fn sources() -> Vec<Choice> {
    capture::choices()
}
#[tauri::command]
fn select_source(
    state: tauri::State<'_, Arc<App>>,
    id: String,
    session: u64,
    local: bool,
) -> Result<(), &'static str> {
    let scope = capture::choices()
        .into_iter()
        .find(|v| v.id == id)
        .ok_or("窗口已关闭")?
        .scope;
    let mut i = state.lock();
    if session != i.clock.stamp().session || local != i.link.is_none() {
        return Err("模式或会话已变化，请重新选择");
    }
    if local && !matches!(scope, Scope::Window { .. }) {
        return Err("本机模式只支持单个窗口");
    }
    let instance = native_input::window_start(scope);
    if matches!(scope, Scope::Window { .. }) && instance.is_none() {
        return Err("无法核实窗口身份，请重新选择");
    }
    if scope != i.clock.scope || instance != i.selected_instance {
        i.selected_instance = instance;
        i.clock.select(scope);
        i.stop_visual();
        let stamp = i.clock.stamp();
        i.memory.screen(stamp, "切换目标窗口");
        i.history.clear();
        if i.clock.mode == Mode::Flow {
            state.begin(&mut i)
        } else {
            i.notice(if instance.is_some() {
                "已选择窗口 · 等待 Flow"
            } else {
                "已选择显示器"
            });
            bar::redraw(i.bar)
        }
    }
    Ok(())
}
#[tauri::command]
fn type_line(
    state: tauri::State<'_, Arc<App>>,
    text: String,
    session: u64,
) -> Result<(), &'static str> {
    state.submit(text, None, session)?;
    if let Some(w) = state.handle.get_webview_window("main")
        && w.hide().is_err()
    {
        state.takeover();
        return Err("无法关闭输入框，已中止");
    }
    Ok(())
}
#[tauri::command]
fn dismiss(window: tauri::WebviewWindow) {
    let _ = window.hide();
}
#[tauri::command]
fn audio_mode(
    state: tauri::State<'_, Arc<App>>,
    input: bool,
    enabled: bool,
    session: u64,
) -> Result<(), &'static str> {
    state.inner().change_audio(input, Some((session, enabled)))
}
#[tauri::command]
fn companion_mode(
    state: tauri::State<'_, Arc<App>>,
    enabled: bool,
    session: u64,
) -> Result<(), &'static str> {
    let mut i = state.lock();
    if i.clock.stamp().session != session {
        return Err("会话已变化，请重新确认");
    }
    if i.link.is_none() || i.clock.mode != Mode::Flow || i.clock.mic || i.busy {
        return Err("请先连接并开启 Flow，关闭麦克风后再切换");
    }
    if let Some(network) = i.network.take() {
        network.abort();
    }
    i.live.recognition_only(false);
    i.duplex = enabled;
    i.clock.replies = enabled;
    i.notice(if enabled {
        "本轮已允许实时陪看"
    } else {
        "仅语音识别 · 实时陪看已关"
    });
    Ok(())
}
#[tauri::command]
fn settings(
    state: tauri::State<'_, Arc<App>>,
    automation: bool,
    scene: Scene,
    session: u64,
) -> Result<(), &'static str> {
    let mut i = state.lock();
    if i.clock.stamp().session != session {
        return Err("会话已变化，请重新确认");
    }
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
    let local = i.link.is_none();
    i.notice(if automation {
        "已允许执行 · 需明确指令"
    } else if local {
        "本机 · 操作已关闭"
    } else {
        "只读观察 · 不执行操作"
    });
    Ok(())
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
        "end" => state.stop("已停止 Flow"),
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
// Only explicit workstation actions need to load a previous destination.
fn workstation_host(app: &App) -> String {
    let path = {
        let i = app.lock();
        if !i.host.is_empty() {
            return i.host.clone();
        }
        i.saved_host.clone()
    };
    path.and_then(|p| std::fs::read_to_string(p).ok())
        .filter(|v| flow_transport::valid_dns(v))
        .unwrap_or_default()
}
#[tauri::command]
fn forget(state: tauri::State<'_, Arc<App>>, user: String) -> bool {
    flow_transport::valid_user(&user) && vault::forget(&workstation_host(&state), &user)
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
        workstation_host(&state)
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
    if id != i.login_id || i.clock.mode != Mode::Waiting {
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
            let mut state = Inner::new();
            state.clock.replies = false;
            state.saved_host = a
                .path()
                .app_config_dir()
                .ok()
                .map(|d| d.join("host"))
                .filter(|p| p.is_file());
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
                    } else if i.selected_instance.is_some()
                        && native_input::window_start(i.clock.scope) != i.selected_instance
                    {
                        i.stop("所选窗口已关闭或更换，Flow 已停止");
                        i.selected_instance = None;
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
            start_flow,
            practice,
            settings,
            temporary_review_mode,
            sources,
            select_source,
            control,
            audio_mode,
            companion_mode,
            type_line,
            login,
            forget,
            dismiss
        ])
        .run(tauri::generate_context!())
        .expect("desktop initialization failed");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utterance() -> (Inner, Stamp) {
        let mut session = Inner::new();
        session.clock.select(Scope::Window { hwnd: 1, pid: 2 });
        assert!(session.clock.start(true, true));
        session.clock.microphone(true);
        let stamp = session.clock.record(Event::VoiceStart).unwrap();
        session
            .memory
            .start_recognition(stamp, Source::WindowsSpeech);
        session.clock.record(Event::VoiceEnd);
        (session, stamp)
    }
    #[test]
    fn recognition_can_end_before_the_command_queue() {
        let (mut session, stamp) = utterance();
        session.automation = false;
        assert!(!session.record_speech(stamp, native_input::serial(), "点击蓝色按钮"));
        assert_eq!(session.view().transcript, "点击蓝色按钮");
        assert!(!session.memory.query("另一个问题").contains("点击蓝色按钮"));
        assert!(!session.memory.snapshot().contains("点击蓝色按钮"));
        assert!(!session.clock.authorize(stamp));
        let (mut session, stamp) = utterance();
        assert!(session.record_speech(stamp, native_input::serial(), "新建标签页"));
        assert_eq!(session.view().transcript, "新建标签页");
    }
    #[test]
    fn recognition_after_takeover_is_passive_and_after_stop_is_discarded() {
        let (mut session, stamp) = utterance();
        assert!(!session.record_speech(
            stamp,
            native_input::serial().wrapping_add(1),
            "新建标签页"
        ));
        assert_eq!(session.view().transcript, "新建标签页");
        assert!(!session.memory.query("另一个问题").contains("新建标签页"));
        session.clock.stop();
        session.memory.reset();
        assert!(!session.record_speech(stamp, native_input::serial(), "点击蓝色按钮"));
        assert_eq!(session.view().transcript, "");
    }
}

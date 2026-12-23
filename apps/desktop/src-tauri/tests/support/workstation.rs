//! Explicit workstation integration test. No screen, microphone, playback,
//! input dispatcher, remote shell, configuration writes or saved credentials.
//! All model inputs are drawn/synthesized here in memory.
#[path = "scene.rs"]
mod scene;

use flow_core::{
    Event, Scope, Timeline,
    automation::{Kind, OWL, PLAN, Point, Result, Step, VERIFY, point, verified},
    grounding::{self, Crop},
    guard::Surface,
    session::{SessionManager, Source},
    wire::Service,
};
use flow_transport::Connection;
use std::time::Instant;
use windows::Win32::{Foundation::HANDLE, System::Console::*};
use zeroize::Zeroizing;

struct ConsoleGuard(HANDLE, CONSOLE_MODE);
impl Drop for ConsoleGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = SetConsoleMode(self.0, self.1);
        }
    }
}
fn private_line() -> Result<Zeroizing<String>> {
    const NEED: &str = "Requires a local interactive console";
    unsafe {
        let h = GetStdHandle(STD_INPUT_HANDLE).map_err(|_| NEED)?;
        let mut mode = CONSOLE_MODE::default();
        GetConsoleMode(h, &mut mode).map_err(|_| NEED)?;
        let _restore = ConsoleGuard(h, mode);
        SetConsoleMode(
            h,
            CONSOLE_MODE((mode.0 | ENABLE_LINE_INPUT.0) & !ENABLE_ECHO_INPUT.0),
        )
        .map_err(|_| NEED)?;
        let mut active = CONSOLE_MODE::default();
        GetConsoleMode(h, &mut active).map_err(|_| NEED)?;
        if active.0 & ENABLE_ECHO_INPUT.0 != 0 {
            return Err(NEED);
        }
        let mut buf = Zeroizing::new([0u16; 2048]);
        let mut n = 0;
        eprintln!("Private workstation input (host user password), echo off:");
        ReadConsoleW(h, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n, None)
            .map_err(|_| NEED)?;
        let mut line = Zeroizing::new(String::from_utf16(&buf[..n as usize]).map_err(|_| NEED)?);
        if !line.ends_with('\n') {
            return Err("Incomplete input");
        }
        while line.ends_with(['\r', '\n']) {
            line.pop();
        }
        Ok(line)
    }
}
async fn connect() -> Result<Connection> {
    let line = private_line()?;
    let mut fields = line.splitn(3, ' ');
    let host = fields.next().ok_or("Missing host")?.to_owned();
    let user = fields.next().ok_or("Missing username")?.to_owned();
    let pass = Zeroizing::new(fields.next().ok_or("Missing password")?.to_owned());
    drop(line);
    // Production path including the Ed25519 host key pin before authentication.
    Connection::login(&host, user, pass).await
}

fn surface() -> Surface {
    Surface {
        scope: Scope::Monitor(0),
        left: 0,
        top: 0,
        width: scene::SIZE.0 as u32,
        height: scene::SIZE.1 as u32,
        dpi: 96,
        foreground: 42,
        pid: 17,
        process_start: 3,
        roi: 0,
    }
}
fn map(p: Point) -> Result<(i32, i32)> {
    surface().map(p[0], p[1]).ok_or(grounding::RANGE)
}
fn delta(p: Point, goal: (i32, i32)) -> Result<(u32, u32)> {
    let (x, y) = map(p)?;
    Ok((x.abs_diff(goal.0), y.abs_diff(goal.1)))
}

async fn locate(
    c: &Connection,
    rgb: &[u8],
    label: &str,
    anchor: Option<(Point, usize)>,
) -> Result<Point> {
    let crop = match anchor {
        Some((p, i)) => Some(Crop::around(scene::SIZE, p, i).ok_or(grounding::RANGE)?),
        None => None,
    };
    let (jpeg, description) = match crop {
        Some(r) => (
            r.encode(rgb).ok_or("crop")?,
            format!(
                "这是局部放大图，位置描述来自原画面。只按当前局部图的 0 到 999 坐标定位可见控件中心。目标：{label}"
            ),
        ),
        None => (
            grounding::overview(rgb, scene::SIZE).ok_or("overview")?,
            label.to_string(),
        ),
    };
    let reply = c.infer(Service::Owl, &jpeg, OWL, &description, 48).await?;
    let p = point(&reply)?;
    if let Some(r) = crop {
        r.project(p).ok_or(grounding::RANGE)
    } else {
        Ok(p)
    }
}
async fn check_grounding(c: &Connection, rgb: &[u8], label: &str, goal: (i32, i32)) -> Result<()> {
    let seed = locate(c, rgb, label, None).await?;
    let mut first = None;
    let mut count = 0;
    for i in 0..grounding::RETRIES {
        let p = match locate(c, rgb, label, Some((seed, i))).await {
            Ok(p) if grounding::nearby(seed, p, surface()) => p,
            Ok(_) | Err(grounding::UNCERTAIN | grounding::RANGE) => continue,
            Err(reason) => return Err(reason),
        };
        count += 1;
        let Some(a) = first else {
            first = Some(p);
            continue;
        };
        if !grounding::agree(a, p, surface()) {
            continue;
        }
        let (dx, dy) = delta(p, goal)?;
        let (ax, ay) = delta(a, goal)?;
        eprintln!(
            "Vision: full={:?} local={:?} second={:?} max_error=({}, {})px observations={count}",
            map(seed)?,
            map(a)?,
            map(p)?,
            dx.max(ax),
            dy.max(ay)
        );
        if dx.max(ax) > 12 || dy.max(ay) > 12 {
            return Err("outside expected tolerance");
        }
        return Ok(());
    }
    Err("no reliable pair of local detections")
}

fn context(original: &str) -> SessionManager {
    let mut t = Timeline::default();
    assert!(t.start(true, true));
    let stamp = t.record(Event::Typed(original.to_string())).unwrap();
    let mut memory = SessionManager::default();
    memory.record(stamp, Source::Typed, original);
    memory.begin(stamp, original);
    memory
}
async fn plan(c: &Connection, rgb: &[u8], original: &str) -> Result<Step> {
    let memory = context(original);
    let task = memory.query(&format!(
        "本轮指令 {original}\n同时输入（仅作上下文）文字：{original}\n已复查步骤 []"
    ));
    let jpeg = grounding::overview(rgb, scene::SIZE).ok_or("overview")?;
    let step = Step::parse(
        &c.infer(Service::Planner, &jpeg, PLAN, &task, 256).await?,
        original,
    )?;
    if step.kind != Kind::Click {
        return Err("expected a single click proposal");
    }
    Ok(step)
}

async fn verify_count(
    c: &Connection,
    rgb: &[u8],
    original: &str,
    description: &str,
) -> Result<bool> {
    let memory = context(original);
    let task = memory.query(&format!(
        "核实刚才的动作 {description}。练习页原来计数为 0，只有明确显示点击蓝色按钮 1 次才算成功。"
    ));
    let jpeg = grounding::overview(rgb, scene::SIZE).ok_or("overview")?;
    let reply = c.infer(Service::Planner, &jpeg, VERIFY, &task, 64).await?;
    Ok(verified(&reply))
}

// The only dispatcher linked into this test crate is the simulation. A
// successful model decision can change only a bit of our synthetic drawing.
pub fn trace_inference(role: &str, result: &Result<String>) {
    match result {
        Err(e) => eprintln!("Controller: model request failed ({e})"),
        Ok(raw) if role == PLAN => {
            let value = serde_json::from_str::<serde_json::Value>(raw);
            if let Ok(v) = &value {
                let schema = ["kind", "target", "end", "text", "combo", "review"].map(|k| {
                    let ty = match v.get(k) {
                        None => "absent",
                        Some(serde_json::Value::Null) => "null",
                        Some(serde_json::Value::Bool(_)) => "bool",
                        Some(serde_json::Value::Number(_)) => "number",
                        Some(serde_json::Value::String(s))
                            if matches!(s.as_str(), "true" | "false") =>
                        {
                            "bool as string"
                        }
                        Some(serde_json::Value::String(_)) => "string",
                        Some(serde_json::Value::Array(_)) => "array",
                        Some(serde_json::Value::Object(_)) => "object",
                    };
                    (k, ty)
                });
                if let Err(e) = serde_json::from_str::<Step>(raw) {
                    eprintln!(
                        "Controller schema: {schema:?}, invalid column={}, duplicate={}",
                        e.column(),
                        e.to_string().contains("duplicate field")
                    );
                }
            }
            let kind = value
                .as_ref()
                .ok()
                .and_then(|v| serde_json::from_value::<Kind>(v["kind"].clone()).ok());
            let extra_fields = value
                .as_ref()
                .ok()
                .and_then(|v| v.as_object())
                .is_some_and(|o| {
                    o.keys().any(|k| {
                        !["kind", "target", "end", "text", "combo", "review"].contains(&k.as_str())
                    })
                });
            eprintln!(
                "Controller: plan_json={} kind={kind:?} extra_fields={extra_fields} fenced={} bytes={}",
                value.is_ok(),
                raw.trim().starts_with("```"),
                raw.len()
            );
        }
        Ok(raw) if role == VERIFY => eprintln!("Controller: postcondition={}", verified(raw)),
        Ok(raw) if role == OWL => eprintln!("Controller: valid_point={}", point(raw).is_ok()),
        _ => {}
    }
}
pub fn is_fixture(s: Surface) -> bool {
    s == surface()
}
pub fn record_mock_click(step: &Step, pos: (i32, i32)) -> Result<()> {
    if step.kind != Kind::Click
        || crate::SENT.get() != 0
        || pos.0.abs_diff(scene::BLUE.0) > 12
        || pos.1.abs_diff(scene::BLUE.1) > 12
    {
        return Err("rejected non-fixture input");
    }
    eprintln!("Controller: mock single click at {pos:?}");
    crate::SENT.set(1);
    Ok(())
}

async fn flow(server: &std::sync::Arc<Connection>, transcript: String) -> Result<()> {
    use crate::{Case, GENERATION, SENT, capture, driver, native_input, shell};
    use flow_core::guard::Consent;
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };
    use tokio::{sync::watch, time::sleep};
    let then = Instant::now();
    SENT.set(0);
    GENERATION.set(1);
    let mut clock = Timeline::default();
    assert!(clock.start(true, true));
    clock.microphone(true);
    let mut memory = SessionManager::default();
    let start = clock.record(Event::VoiceStart).unwrap();
    memory.voice_start(start);
    clock.record(Event::VoiceEnd);
    let intent = clock
        .record(Event::Transcript(transcript.clone()))
        .ok_or("invalid ASR")?;
    memory.record(intent, Source::Paraformer, &transcript);
    let app = Arc::new(shell::App {
        inner: Mutex::new(shell::Inner {
            clock,
            memory,
            selected_instance: None,
            automation: true,
            hotkey: true,
            raw: true,
            diag: Default::default(),
            review: None,
            bar: 1,
            busy: false,
            status: String::new(),
        }),
        priority: Default::default(),
    });
    let conn = Arc::new(shell::Connection {
        case: Case::Pass,
        calls: Default::default(),
        live: Some(server.clone()),
    });
    let (tx, rx) = watch::channel(None);
    let frames = [false, true].map(|clicked| {
        let rgb = scene::browser(clicked);
        let jpeg = flow_core::live::jpeg(&rgb, scene::SIZE, (960, 960), 82).unwrap();
        (rgb, jpeg)
    });
    let confirmations = std::cell::Cell::new(0);
    let scene = async {
        loop {
            sleep(Duration::from_millis(85)).await;
            let mut i = app.lock();
            if let Some(review) = i.review.take() {
                // A fixture may authorize only the first blue-button action,
                // and only for this synthetic geometry. No backend can execute.
                let (x, y) = review.proposal.point;
                let (u, v) = surface().map(x, y).unwrap();
                if u.abs_diff(scene::BLUE.0) <= 12
                    && v.abs_diff(scene::BLUE.1) <= 12
                    && review.proposal.surface == surface()
                    && confirmations.get() == 0
                {
                    confirmations.set(1);
                    let _ = review
                        .accept
                        .send(Consent::from_local_confirmation(&review.proposal));
                }
            }
            let index = SENT.get();
            let (rgb, jpeg) = &frames[index];
            tx.send_replace(Some(capture::Frame {
                at: i.clock.stamp(),
                revision: index as u64 + 1,
                geo: Some(native_input::Geometry { surface: surface() }),
                dims: scene::SIZE,
                rgb: rgb.clone(),
                jpeg: jpeg.clone(),
            }));
        }
    };
    let handled = tokio::select! {
        _=scene=>unreachable!(),
        result=driver::handle(&app,Some((&conn,&rx)),intent,native_input::serial())=>result
    };
    let i = app.lock();
    eprintln!("Controller: final stage = {}", i.status);
    let completed = i.status.contains("已完成")
        && i.memory
            .ledger
            .completed_steps
            .iter()
            .any(|s| s.contains("复查通过"));
    let calls = conn.calls.lock().unwrap();
    let planners = calls.iter().filter(|s| **s == Service::Planner).count();
    let points = calls.iter().filter(|s| **s == Service::Owl).count();
    eprintln!(
        "Controller: handled={handled}, proposals={}, dispatches={}, completed={completed}, planner={planners}, locator={points}, elapsed={}ms",
        confirmations.get(),
        SENT.get(),
        then.elapsed().as_millis()
    );
    if handled
        && confirmations.get() == 1
        && SENT.get() == 1
        && completed
        && (2..=3).contains(&planners)
        && points >= 3
    {
        Ok(())
    } else {
        Err("live controller did not complete one verified step")
    }
}

async fn transcribe(c: &Connection, phrase: &str) -> Result<String> {
    use flow_core::audio::{Edge, Vad};
    let mut v = Vad::default();
    let mut speech = Vec::new();
    for samples in crate::pcm::synthetic(phrase).as_chunks::<320>().0 {
        if let Edge::End(voice) = v.feed(samples) {
            speech.push(voice);
        }
    }
    if speech.len() != 1 {
        return Err("expected one test utterance");
    }
    let text = c.transcribe(&speech[0]).await?;
    let parsed = flow_core::local::parse(&text);
    let expected = flow_core::local::parse(phrase);
    let exact = text.trim_end_matches(['。', '！', '!', '.', ',', '，']) == phrase;
    eprintln!(
        "ASR: equivalent={} exact={} actionable={}",
        parsed == expected,
        exact,
        parsed.is_ok()
    );
    if exact && parsed == expected {
        Ok(text)
    } else {
        Err("ASR did not recover the test instruction")
    }
}

async fn evaluate(c: &std::sync::Arc<Connection>) -> bool {
    eprintln!(
        "Authenticated through pinned SSH. Health [planner, companion, locator, speech] = {:?}, planner context={:?}, locator context={:?}, companion capacity={:?}",
        c.healthy, c.planner_ctx, c.owl_ctx, c.mini_ctx
    );
    let mut ok = true;
    let frame = scene::browser(false);
    for (case, command, label, goal) in [
        (
            "button",
            "点击蓝色按钮",
            "页面中间靠左的蓝色按钮",
            scene::BLUE,
        ),
        (
            "plus",
            "点击浏览器顶部标签栏右侧的加号，新建一个标签页",
            "浏览器顶部标签栏右侧用于新建标签页的加号按钮",
            scene::PLUS,
        ),
    ] {
        let then = Instant::now();
        let step = plan(c, &frame, command).await;
        eprintln!(
            "{case} planner: {:?}, {}ms",
            step.as_ref().map(|s| s.kind),
            then.elapsed().as_millis()
        );
        ok &= step.is_ok();
        let target = step.as_ref().map_or(label, |s| s.target.as_str());
        let then = Instant::now();
        let hit = check_grounding(c, &frame, target, goal).await;
        eprintln!(
            "{case} locator: {hit:?}, from_plan={}, {}ms",
            step.is_ok(),
            then.elapsed().as_millis()
        );
        ok &= hit.is_ok();
        if case == "button" {
            let detail = step
                .as_ref()
                .map_or_else(|_| command.to_string(), Step::summary);
            let yes = verify_count(c, &scene::browser(true), command, &detail).await;
            let no = verify_count(c, &frame, command, &detail).await;
            eprintln!("Planner evidence: clicked={yes:?}, unchanged={no:?}");
            ok &= yes == Ok(true) && no == Ok(false);
        }
    }
    for (index, phrase) in ["点击蓝色按钮", "新建标签页", "不要点击蓝色按钮"]
        .into_iter()
        .enumerate()
    {
        let then = Instant::now();
        let result = transcribe(c, phrase).await;
        eprintln!(
            "ASR #{}: {:?}, {}ms",
            index + 1,
            result.as_ref().map(|_| true),
            then.elapsed().as_millis()
        );
        ok &= result.is_ok();
    }
    ok
}

#[tokio::test]
#[ignore = "authorized workstation only, simulated input with the shipped driver"]
async fn workstation_controller() -> Result<()> {
    let server = std::sync::Arc::new(connect().await?);
    let result = async {
        let transcript = transcribe(&server, "点击蓝色按钮").await?;
        flow(&server, transcript).await
    }
    .await;
    server.disconnect().await;
    result
}

#[test]
fn synthetic_practice_has_fixed_landmarks() {
    let frame = scene::browser(false);
    assert_eq!(frame.len(), scene::SIZE.0 * scene::SIZE.1 * 3);
    let offset = (25 * scene::SIZE.0 + 762) * 3;
    assert_eq!(frame[offset..offset + 3], [0x18, 0x25, 0x31]);
    assert_ne!(frame, scene::browser(true));
    assert!(grounding::overview(&frame, scene::SIZE).is_some());
}

#[tokio::test]
#[ignore = "explicitly authorized workstation only, reads login from a non-echoing Windows console"]
async fn workstation_models() -> Result<()> {
    let c = std::sync::Arc::new(connect().await?);
    let ok = evaluate(&c).await;
    c.disconnect().await;
    if ok {
        Ok(())
    } else {
        Err("One or more synthetic model checks failed")
    }
}

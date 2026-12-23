//! Exactly one proposal in flight. The capture task retains only the latest frame.
use crate::shell::Connection;
use crate::{bar, capture::Frame, native_input as input, shell::App};
use flow_core::{
    Event, Stamp,
    automation::*,
    grounding::{self, Crop},
    guard::{self, Consent, Proposal, Risk},
    wire::Service,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{oneshot, watch},
    time::{sleep, timeout},
};
static NEXT: AtomicU64 = AtomicU64::new(1);
pub fn next_id() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}
pub struct Review {
    pub id: u64,
    pub label: String,
    pub proposal: Proposal,
    pub accept: oneshot::Sender<Consent>,
}
pub type Video = watch::Receiver<Option<Frame>>;
pub const STALE: &str = "已接管或任务过期 · 操作暂停";
const OLD: &str = "画面已过期或控件已变化，未继续操作";
pub fn live(app: &App, stamp: Stamp, serial: u64) -> bool {
    let i = app.lock();
    i.automation && i.hotkey && i.raw && i.clock.armed(stamp) && serial == input::serial()
}

// Both local and model-planned actions use the same physical confirmation.
pub async fn consent(
    app: &App,
    stamp: Stamp,
    serial: u64,
    proposal: &Proposal,
    step: &Step,
) -> Result<Option<Consent>> {
    let (accept, rx) = oneshot::channel();
    {
        let mut i = app.lock();
        if !i.clock.armed(stamp) || serial != input::serial() {
            return Err(STALE);
        }
        if proposal.risk == Risk::Ordinary || i.clock.skip_review() {
            return Ok(None);
        }
        let label = step.summary();
        if label
            .chars()
            .map(|c| if c.is_ascii() { 1 } else { 2 })
            .sum::<usize>()
            > 50
        {
            return Err("确认内容过长，请拆分指令或手动操作");
        }
        input::reviewing(true);
        i.review = Some(Review {
            id: proposal.id,
            proposal: proposal.clone(),
            label,
            accept,
        });
        i.notice("等待本机单次确认");
        bar::redraw(i.bar);
    }
    let receipt = timeout(Duration::from_secs(20), rx)
        .await
        .map_err(|_| "确认已超时")?
        .map_err(|_| "已取消操作")?;
    if !live(app, stamp, serial) {
        return Err(STALE);
    }
    Ok(Some(receipt))
}

struct Task<'a> {
    app: &'a Arc<App>,
    link: &'a Arc<Connection>,
    video: Video,
    stamp: Stamp,
    serial: u64,
    original: String,
    voice: bool,
    require_review: bool,
    context: String,
}
impl Task<'_> {
    fn live(&self) -> bool {
        live(self.app, self.stamp, self.serial)
    }
    fn recent(&self) -> Result<Frame> {
        if !self.live() {
            return Err(STALE);
        }
        let f = self.video.borrow().clone().ok_or(OLD)?;
        let t = self.app.lock().clock.stamp();
        if f.at.epoch != t.epoch
            || f.at.session != t.session
            || t.ms.saturating_sub(f.at.ms) > 1100
            || f.geo.is_none()
        {
            return Err(OLD);
        }
        Ok(f)
    }
    async fn fresh(&mut self, after: u64) -> Result<Frame> {
        timeout(Duration::from_millis(2200), async {
            loop {
                if let Ok(f) = self.recent()
                    && f.at.ms > after
                {
                    return Ok(f);
                }
                self.video.changed().await.map_err(|_| OLD)?;
            }
        })
        .await
        .map_err(|_| OLD)?
    }
    async fn locate(&self, f: &Frame, label: &str, crop: Option<Crop>) -> Result<Point> {
        let rgb = f.rgb.clone();
        let dims = f.dims;
        let jpeg = tokio::task::spawn_blocking(move || match crop {
            Some(roi) => roi.encode(&rgb),
            None => grounding::overview(&rgb, dims),
        })
        .await
        .ok()
        .flatten()
        .ok_or("无法准备定位画面")?;
        if !self.live() {
            return Err(STALE);
        }
        let target = if crop.is_some() {
            format!(
                "这是局部放大图，位置描述来自原画面。只按当前局部图的 0 到 999 坐标定位可见控件中心。目标：{label}"
            )
        } else {
            label.to_owned()
        };
        let r = self
            .link
            .infer(Service::Owl, &jpeg, OWL, &target, 48)
            .await?;
        let p = point(&r)?;
        match crop {
            Some(roi) => roi.project(p).ok_or(grounding::RANGE),
            None => Ok(p),
        }
    }
    async fn targets(
        &self,
        f: &Frame,
        step: &Step,
        local: Option<(&[Point], usize)>,
    ) -> Result<Vec<Point>> {
        let mut points = Vec::new();
        for (index, label) in [&step.target, &step.end].into_iter().enumerate() {
            if index == 1 && step.kind != Kind::Drag {
                break;
            }
            let crop = if let Some((anchors, pass)) = local {
                Some(Crop::around(f.dims, anchors[index], pass).ok_or(OLD)?)
            } else {
                None
            };
            let p = self.locate(f, label, crop).await?;
            if let Some((anchors, _)) = local
                && !grounding::nearby(anchors[index], p, f.geo.ok_or(OLD)?.surface)
            {
                return Err(grounding::UNCERTAIN);
            }
            points.push(p);
        }
        Ok(points)
    }
    async fn execute(&mut self, plan: &Frame, step: &Step) -> Result<()> {
        self.app
            .lock()
            .notice(format!("定位 · {}", step.kind.name()));
        let first = self.recent()?;
        let geo = first.geo.ok_or(OLD)?;
        if plan.revision != first.revision || plan.geo != first.geo {
            return Err(input::CHANGED);
        }
        let anchors = self.targets(&first, step, None).await?;
        let refine = matches!(
            step.kind,
            Kind::Click | Kind::DoubleClick | Kind::RightClick | Kind::Move | Kind::Drag
        );
        let mut pass = 0;
        let points = if refine {
            loop {
                self.app.lock().notice(if pass == 0 {
                    "局部放大定位"
                } else {
                    "换范围重新定位"
                });
                let frame = self.recent()?;
                if frame.revision != first.revision
                    || frame.geo != first.geo
                    || frame.dims != first.dims
                {
                    return Err(OLD);
                }
                let located = self.targets(&frame, step, Some((&anchors, pass))).await;
                pass += 1;
                match located {
                    Ok(v) => {
                        if !v
                            .iter()
                            .all(|&p| same_patch(&frame.rgb, &first.rgb, first.dims, p))
                        {
                            return Err(OLD);
                        }
                        break v;
                    }
                    Err(grounding::UNCERTAIN | grounding::RANGE)
                        if pass + 1 < grounding::RETRIES =>
                    {
                        continue;
                    }
                    Err(e) => return Err(e),
                }
            }
        } else {
            anchors.clone()
        };
        let matches = |a: &Frame, b: &Frame| {
            a.revision == b.revision
                && a.geo == b.geo
                && a.dims == b.dims
                && points
                    .iter()
                    .all(|&p| same_patch(&a.rgb, &b.rgb, a.dims, p))
        };
        if !matches(plan, &first) || !matches(&first, &self.recent()?) {
            return Err(OLD);
        }
        let to = points.get(1).map(|&p| geo.pixel(p)).transpose()?;
        let _placement = bar::make_room(geo.pixel(points[0])?, to).await?;
        if !self.live() {
            return Err(STALE);
        }
        let (local, edit) = geo.inspect(step, points[0])?;
        let mut risk = step.risk(&self.original, &local, edit);
        if risk == Risk::Ordinary
            && (self.require_review || (self.voice && self.app.lock().diag.aec))
        {
            risk = Risk::Unknown
        }
        let id = next_id();
        let mut proposal = Proposal {
            stamp: first.at,
            id,
            surface: geo.surface,
            point: (points[0][0], points[0][1]),
            risk,
            text: (step.kind == Kind::Type).then(|| step.text.clone()),
        };
        let consent = consent(self.app, self.stamp, self.serial, &proposal, step).await?;
        // Only re-run grounding, never replay an input. Keep the exact
        // proposed point (and any one-shot consent) across independent views.
        let second = loop {
            self.app.lock().notice(if pass < 2 {
                "复核落点"
            } else {
                "重新复核 · 未点击"
            });
            let now = self.app.lock().clock.stamp().ms;
            let fresh = self.fresh(now).await?;
            if !matches(&first, &fresh) {
                return Err(OLD);
            }
            let checked = self
                .targets(&fresh, step, refine.then_some((&anchors[..], pass)))
                .await;
            pass += 1;
            let retry = refine && pass < grounding::RETRIES;
            let check = match checked {
                Ok(v) => v,
                Err(grounding::UNCERTAIN | grounding::RANGE) if retry => continue,
                Err(e) => return Err(e),
            };
            if check.iter().zip(&points).all(|(&a, &b)| {
                if refine {
                    grounding::agree(a, b, geo.surface)
                } else {
                    close(a, b)
                }
            }) {
                break fresh;
            }
            if !retry {
                return Err("定位复核不一致，未执行");
            }
        };
        let latest = self.recent()?;
        if !matches(&first, &latest)
            || !matches(&second, &latest)
            || geo.inspect(step, points[0])? != (local, edit)
        {
            return Err(OLD);
        }
        proposal.stamp = latest.at;
        let consent = consent.and_then(|c| c.rechecked(&proposal));
        let from = {
            let mut i = self.app.lock();
            if self.serial != input::serial() || !i.automation {
                return Err(STALE);
            }
            guard::validate(&mut i.clock, &proposal, geo.surface, true, consent).ok_or(STALE)?
        };
        // No asynchronous handoff between the final check and dispatch. A cancellation
        // during drag or typing is observed before the next event, with key-up cleanup.
        input::dispatch(step, geo, from, to, || {
            self.live()
                && self
                    .app
                    .lock()
                    .clock
                    .stamp()
                    .ms
                    .saturating_sub(latest.at.ms)
                    < 1500
        })
    }
    async fn run(&mut self) -> Result<&'static str> {
        let mut budget = Budget::default();
        let mut seen = Vec::new();
        let mut reformatted = false;
        // An explicit one-action instruction ends on its own verified
        // postcondition. A second plan could repeat the act under a new name.
        let single = flow_core::local::parse(&self.original)
            .ok()
            .filter(|steps| steps.len() == 1)
            .map(|steps| steps[0].step.kind);
        let mut frame = self.fresh(self.stamp.ms).await?;
        loop {
            budget.call()?;
            let task = format!(
                "本轮指令 {}\n同时输入（仅作上下文）{}\n已复查步骤 {:?}",
                self.original, self.context, seen
            );
            self.app
                .lock()
                .notice(format!("规划第 {} 步", budget.steps + 1));
            let mut task = self.app.lock().memory.query(&task);
            if reformatted && seen.is_empty() {
                task.push_str("\n请重新规划第一步。上次返回的 review 不是布尔类型。普通操作请省略 review，需要确认时写 \"review\":true。");
            }
            let raw = self
                .link
                .infer(Service::Planner, &frame.jpeg, PLAN, &task, 256)
                .await?;
            let mut next = match Step::parse(&raw, &self.original) {
                Ok(next) => next,
                Err(_) if seen.is_empty() && !reformatted && Step::quoted_review(&raw) => {
                    // Never coerce "false" to permission. Re-plan only once
                    // before the first action, on the same unchanged source.
                    reformatted = true;
                    self.app.lock().notice("规划字段格式不符 · 重新规划一次");
                    let recent = self.recent()?;
                    if recent.revision != frame.revision
                        || recent.geo != frame.geo
                        || recent.dims != frame.dims
                    {
                        return Err(OLD);
                    }
                    frame = recent;
                    continue;
                }
                Err(reason) => return Err(reason),
            };
            if reformatted && seen.is_empty() {
                next.review = true;
            }
            match next.kind {
                Kind::Done => {
                    return Ok(if seen.is_empty() {
                        "无需操作"
                    } else {
                        "已完成 · 复查通过"
                    });
                }
                Kind::Ask => return Ok("目标不明确，请补充指令"),
                Kind::Wait => {
                    sleep(Duration::from_millis(400)).await;
                    frame = self.fresh(frame.at.ms).await?;
                    continue;
                }
                _ => {}
            }
            if single.is_some_and(|expected| expected != next.kind) {
                return Err("规划动作与用户的单步指令不符，未执行");
            }
            budget.step()?;
            if seen.last() == Some(&next.summary())
                && !matches!(next.kind, Kind::ScrollDown | Kind::ScrollUp)
            {
                return Err("检测到重复步骤，已停止");
            }
            budget.call()?; // reserve the mandatory post-action verification
            // Keep only semantic targets. No screen points, typed payloads or confirmation receipts.
            let description = format!("{} {}", next.kind.name(), next.target);
            self.app.lock().memory.pending(self.stamp, &description);
            let executed = self.execute(&frame, &next).await;
            self.app.lock().memory.result(
                self.stamp,
                &description,
                executed
                    .as_ref()
                    .map_or_else(|e| *e, |_| "已派发，效果待核实"),
            );
            executed?;
            let after = self.app.lock().clock.stamp().ms;
            self.app.lock().notice("已操作 · 正在复查");
            let observed = self.fresh(after + 280).await?;
            if matches!(
                next.kind,
                Kind::Click | Kind::DoubleClick | Kind::RightClick | Kind::Type
            ) && observed.jpeg == frame.jpeg
            {
                return Err("已派发一次，画面未见变化，未能核实");
            }
            frame = observed;
            let question = self
                .app
                .lock()
                .memory
                .query(&format!("核实刚才的动作 {}", next.summary()));
            let check = self
                .link
                .infer(Service::Planner, &frame.jpeg, VERIFY, &question, 64)
                .await?;
            let ok = verified(&check);
            self.app.lock().memory.result(
                self.stamp,
                &description,
                if ok {
                    "已复查通过"
                } else {
                    "未能证实效果"
                },
            );
            if !ok {
                return Err("未能证实操作效果，已停止");
            }
            if single.is_some() {
                return Ok("已完成 · 复查通过");
            }
            seen.push(next.summary());
            frame = self.recent()?;
        }
    }
}
pub async fn handle(
    app: &Arc<App>,
    online: Option<(&Arc<Connection>, &Video)>,
    stamp: Stamp,
    serial: u64,
) -> bool {
    let (original, voice, context, require_review, local) = {
        let mut i = app.lock();
        let Some((original, voice)) = i.clock.inputs().find_map(|(s, e)| match e {
            Event::Transcript(t) if *s == stamp => Some((t.clone(), true)),
            Event::Typed(t) if *s == stamp => Some((t.clone(), false)),
            _ => None,
        }) else {
            return false;
        };
        let correction = i.memory.continuation(&original);
        let tab = flow_core::local::new_tab(&original);
        let local =
            online.is_none() || (tab && matches!(i.clock.scope, flow_core::Scope::Window { .. }));
        if online.is_none() && !i.automation {
            i.notice("电脑操作已关闭，未执行");
            return true;
        }
        if !i.automation || (!local && !tab && !requested(&original) && !correction) {
            return false;
        }
        if local && let Err(reason) = flow_core::local::parse(&original) {
            i.notice(reason);
            return true;
        }
        if serial != input::serial() || !i.hotkey || !i.raw || !i.clock.authorize(stamp) {
            i.notice(STALE);
            return true;
        }
        // References and corrections get one-step confirmation even for trusted edit controls.
        let require_review = correction
            || ["第", "刚才", "上文", "搜索"]
                .iter()
                .any(|p| original.contains(p));
        i.memory.begin(stamp, &original);
        i.busy = true;
        app.priority.notify_one();
        (
            original,
            voice,
            i.clock.question(stamp).unwrap_or_default(),
            require_review,
            local,
        )
    };
    let run = async {
        if local {
            return crate::local_driver::run(app, stamp, serial, &original).await;
        }
        let (link, video) = online.ok_or("视觉服务尚未连接")?;
        let mut task = Task {
            app,
            link,
            video: video.clone(),
            stamp,
            serial,
            original,
            voice,
            require_review,
            context,
        };
        task.run().await
    };
    let result = tokio::select! {
      r=timeout(Duration::from_millis(MAX_MS),run)=>r.unwrap_or(Err("任务超时 · 90 秒")),
      _=async{loop{sleep(Duration::from_millis(20)).await;
        if serial!=input::serial() || !app.lock().clock.armed(stamp){break}
      }}=>Err(STALE)
    };
    let mut i = app.lock();
    if i.clock.active(stamp) {
        let outcome = match result {
            Ok(s) | Err(s) => s,
        };
        i.memory.finish(stamp, outcome);
        i.busy = false;
        i.clear_review();
        if i.clock.current(stamp) {
            i.clock.invalidate();
            i.notice(outcome)
        }
    }
    true
}

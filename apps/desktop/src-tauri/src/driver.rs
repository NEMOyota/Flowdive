//! Exactly one proposal in flight. The capture task retains only the latest frame.
use crate::shell::Connection;
use crate::{bar, capture::Frame, native_input as input, shell::App};
use flow_core::{
    Event, Stamp,
    automation::*,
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
pub struct Review {
    pub id: u64,
    pub label: String,
    pub proposal: Proposal,
    pub accept: oneshot::Sender<Consent>,
}
pub type Video = watch::Receiver<Option<Frame>>;
const STALE: &str = "已接管或任务过期 · 操作暂停";
const OLD: &str = "画面已过期或控件已变化，未继续操作";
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
        let i = self.app.lock();
        i.automation
            && i.hotkey
            && i.raw
            && i.clock.armed(self.stamp)
            && self.serial == input::serial()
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
    async fn locate(&self, f: &Frame, label: &str) -> Result<Point> {
        let r = self
            .link
            .infer(Service::Owl, &f.jpeg, OWL, label, 48)
            .await?;
        point(&r)
    }
    async fn targets(&self, f: &Frame, step: &Step) -> Result<Vec<Point>> {
        let mut v = vec![self.locate(f, &step.target).await?];
        if step.kind == Kind::Drag {
            v.push(self.locate(f, &step.end).await?)
        }
        Ok(v)
    }
    async fn review(&self, proposal: Proposal, label: String) -> Result<Consent> {
        let (accept, rx) = oneshot::channel();
        {
            let mut i = self.app.lock();
            if !i.clock.armed(self.stamp) || self.serial != input::serial() {
                return Err(STALE);
            }
            input::reviewing(true);
            i.review = Some(Review {
                id: proposal.id,
                proposal,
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
        if !self.live() {
            return Err(STALE);
        }
        Ok(receipt)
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
        let points = self.targets(&first, step).await?;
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
        let (local, edit) = geo.inspect(step, points[0])?;
        let mut risk = step.risk(&self.original, &local, edit);
        if risk == Risk::Ordinary
            && (self.require_review || (self.voice && self.app.lock().diag.aec))
        {
            risk = Risk::Unknown
        }
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut proposal = Proposal {
            stamp: first.at,
            id,
            surface: geo.surface,
            point: (points[0][0], points[0][1]),
            risk,
            text: (step.kind == Kind::Type).then(|| step.text.clone()),
        };
        let consent = if risk != Risk::Ordinary {
            let label = step.summary();
            if label
                .chars()
                .map(|c| if c.is_ascii() { 1 } else { 2 })
                .sum::<usize>()
                > 50
            {
                return Err("确认内容过长，请拆分指令或手动操作");
            }
            Some(self.review(proposal.clone(), label).await?)
        } else {
            None
        };
        self.app.lock().notice("复核落点");
        let now = self.app.lock().clock.stamp().ms;
        let second = self.fresh(now).await?;
        if !matches(&first, &second) {
            return Err(OLD);
        }
        let check = self.targets(&second, step).await?;
        if !check.iter().zip(&points).all(|(&a, &b)| close(a, b)) {
            return Err("两次定位不一致，未执行");
        }
        let latest = self.recent()?;
        if !matches(&first, &latest)
            || !matches(&second, &latest)
            || geo.inspect(step, points[0])? != (local, edit)
        {
            return Err(OLD);
        }
        proposal.stamp = latest.at;
        let consent = consent.and_then(|c| c.rechecked(&proposal));
        let to = points.get(1).map(|&p| geo.pixel(p)).transpose()?;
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
            let task = self.app.lock().memory.query(&task);
            let raw = self
                .link
                .infer(Service::Planner, &frame.jpeg, PLAN, &task, 256)
                .await?;
            let next = Step::parse(&raw, &self.original)?;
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
            frame = self.fresh(after + 280).await?;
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
            seen.push(next.summary());
            frame = self.recent()?;
        }
    }
}
pub async fn handle(
    app: &Arc<App>,
    link: &Arc<Connection>,
    video: &Video,
    stamp: Stamp,
    serial: u64,
) -> bool {
    let (original, voice, context, require_review) = {
        let mut i = app.lock();
        let Some((original, voice)) = i.clock.inputs().find_map(|(s, e)| match e {
            Event::Transcript(t) if *s == stamp => Some((t.clone(), true)),
            Event::Typed(t) if *s == stamp => Some((t.clone(), false)),
            _ => None,
        }) else {
            return false;
        };
        let correction = i.memory.continuation(&original);
        if !i.automation || (!requested(&original) && !correction) {
            return false;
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
        )
    };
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
    let result = tokio::select! {
      r=timeout(Duration::from_millis(MAX_MS),task.run())=>r.unwrap_or(Err("任务超时 · 90 秒")),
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

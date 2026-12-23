//! The local driver uses fresh accessibility observations instead of a video
//! feed. The sole input sink and the revocation policy are shared with vision.
use crate::{
    access::{self, Observation, Phase},
    bar,
    driver::{self, STALE},
    native_input as input,
    shell::App,
};
use flow_core::{
    Scope, Stamp,
    automation::{Budget, Kind, Result},
    guard::{self, Proposal},
    local::{self, Action, CHANGED, UNVERIFIED},
};
use std::time::{Duration, Instant};
use tokio::time::sleep;

struct Run<'a> {
    app: &'a App,
    stamp: Stamp,
    serial: u64,
    scope: Scope,
    instance: u64,
    original: &'a str,
}
impl Run<'_> {
    fn live(&self) -> bool {
        driver::live(self.app, self.stamp, self.serial)
    }
    fn selected(&self) -> Option<input::Geometry> {
        input::selected(self.scope, self.instance)
    }
    async fn foreground(&self) -> Result<input::Geometry> {
        // The Tauri input panel has just been hidden. Wait for the selected
        // window to regain focus, but never activate a different app ourselves.
        for _ in 0..26 {
            if !self.live() {
                return Err(STALE);
            }
            if let Some(geo) = self.selected() {
                geo.local_allowed()?;
                return Ok(geo);
            }
            sleep(Duration::from_millis(40)).await;
        }
        Err("请将所选窗口置于前台，再从悬浮条输入指令")
    }
    async fn execute(
        &self,
        action: &Action,
        previous: Option<&Observation>,
    ) -> Result<Observation> {
        let g = self.foreground().await?;
        // Chromium sometimes populates its accessibility tree on the first
        // request. Retry only a missing initial node. No second chance for
        // ambiguity, a changed target, consent or a dispatched action.
        let mut located = access::observe(g, action, Phase::Locate, self.serial).await;
        for delay in [90, 180, 300] {
            if !matches!(located, Err(local::MISSING | local::NO_TAB)) {
                break;
            }
            sleep(Duration::from_millis(delay)).await;
            if !self.live() || self.selected() != Some(g) {
                return Err(STALE);
            }
            located = access::observe(g, action, Phase::Locate, self.serial).await;
        }
        let first = located?;
        if !self.live() {
            return Err(STALE);
        }
        if previous.is_some_and(|p| !p.same_element(&first)) {
            return Err(CHANGED);
        }
        let effective = if first.shortcut && action.step.kind != Kind::Hotkey {
            action.tab_shortcut()?
        } else {
            action.clone()
        };
        let step = &effective.step;
        let point = first.point;
        let _placement = bar::make_room(g.pixel(point)?, None).await?;
        let (context, edit) = g.inspect_local(step, point)?;
        let risk = step.risk(self.original, &context, edit);
        let mut proposal = Proposal {
            stamp: self.app.lock().clock.stamp(),
            id: driver::next_id(),
            surface: g.surface,
            point: (point[0], point[1]),
            risk,
            text: (step.kind == Kind::Type).then(|| step.text.clone()),
        };
        let consent = driver::consent(self.app, self.stamp, self.serial, &proposal, step).await?;
        if !self.live() {
            return Err(STALE);
        }
        self.app.lock().notice(if first.shortcut {
            "复核标签栏 · Ctrl+T"
        } else {
            "复核控件和落点"
        });
        // Provider calls may block. Age the observation from BEFORE that call.
        let at = self.app.lock().clock.stamp();
        let fresh = access::observe(g, action, Phase::Recheck, self.serial).await?;
        if first != fresh || g.inspect_local(step, point)? != (context, edit) {
            return Err(CHANGED);
        }
        proposal.stamp = at;
        let consent = consent.and_then(|c| c.rechecked(&proposal));
        let from = {
            let mut i = self.app.lock();
            if self.serial != input::serial()
                || !i.automation
                || !i.hotkey
                || !i.raw
                || !i.clock.armed(self.stamp)
            {
                return Err(STALE);
            }
            guard::validate(&mut i.clock, &proposal, g.surface, true, consent).ok_or(STALE)?
        };
        // No async or model calls between the final check and the one dispatch.
        input::dispatch_checked(
            step,
            g,
            from,
            None,
            || self.live() && self.app.lock().clock.stamp().ms.saturating_sub(at.ms) < 1500,
            || access::check_hover(g, action, self.serial, &fresh),
        )?;
        self.app.lock().notice("已派发 · 验证变化");
        // Only re-read after dispatch. Never retry the click or fall back to
        // a second mechanism on an unverified result.
        let start = Instant::now();
        for delay in [80, 130, 220, 350, 500, 700] {
            sleep(Duration::from_millis(delay)).await;
            if !self.live() {
                return Err(STALE);
            }
            if start.elapsed() > Duration::from_secs(3) {
                break;
            }
            let Some(now) = self.selected() else {
                return Err(UNVERIFIED);
            };
            if now.surface != g.surface {
                return Err(UNVERIFIED);
            }
            if let Ok(after) = access::observe(now, action, Phase::After, self.serial).await
                && self.live()
                && first.verified(&after, &effective)
            {
                return Ok(after);
            }
        }
        Err(UNVERIFIED)
    }
}

pub async fn run(app: &App, stamp: Stamp, serial: u64, original: &str) -> Result<&'static str> {
    let (scope, instance) = {
        let i = app.lock();
        (
            i.clock.scope,
            i.selected_instance.ok_or("请重新选择普通权限窗口")?,
        )
    };
    let run = Run {
        app,
        stamp,
        serial,
        scope,
        instance,
        original,
    };
    let plan = local::parse(original)?;
    let mut previous = None;
    let mut budget = Budget::default();
    let start = Instant::now();
    let steps = plan.len();
    for action in &plan {
        budget.step()?;
        let description = format!("{} {}", action.step.kind.name(), action.step.target);
        {
            let mut i = app.lock();
            i.notice(format!("本机定位 · {}/{}", budget.steps, steps));
            i.memory.pending(stamp, &description);
        }
        let result = run.execute(action, previous.as_ref()).await;
        app.lock().memory.result(
            stamp,
            &description,
            result.as_ref().map_or_else(|e| *e, |_| "已复查通过"),
        );
        previous = Some(result?);
    }
    let mut i = app.lock();
    if i.clock.current(stamp) {
        i.notice(format!(
            "本机完成 {steps} 步 · {} ms（含确认）",
            start.elapsed().as_millis()
        ));
    }
    Ok(if plan[0].target == local::Target::BrowserTab {
        "已核实 · 新增 1 个标签页"
    } else if plan.last().is_some_and(|a| a.step.kind == Kind::Type) {
        "已核实 · 原文输入一致"
    } else {
        "已完成 · 控件复查通过"
    })
}

//! Proposal validation only. There is deliberately no command for injecting input.
use crate::{Scope, Stamp, Timeline};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Surface {
    pub scope: Scope,
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub foreground: isize,
    pub pid: u32,
    pub process_start: u64,
    pub roi: u64,
}
impl Surface {
    pub fn map(self, x: u16, y: u16) -> Option<(i32, i32)> {
        if x >= 1000 || y >= 1000 || self.width == 0 || self.height == 0 {
            return None;
        }
        let scale = |v: u16, w: u32, o: i32| {
            i32::try_from(i64::from(v) * i64::from(w) / 1000 + i64::from(o)).ok()
        };
        Some((
            scale(x, self.width, self.left)?,
            scale(y, self.height, self.top)?,
        ))
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Risk {
    Ordinary,
    Delete,
    Send,
    Login,
    Pay,
    Install,
    Terminal,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub stamp: Stamp,
    pub id: u64,
    pub surface: Surface,
    pub point: (u16, u16),
    pub risk: Risk,
    pub text: Option<String>,
}
pub struct Consent(Proposal);
impl Consent {
    /// Redeem once after a second independent grounding and pixel check.
    /// Only capture time may advance. The task, surface, target and id are immutable.
    pub fn rechecked(mut self, next: &Proposal) -> Option<Self> {
        if self.0.stamp.ms > next.stamp.ms || next.stamp.ms - self.0.stamp.ms > 25_000 {
            return None;
        }
        self.0.stamp.ms = next.stamp.ms;
        (self.0 == *next).then_some(self)
    }
    pub fn from_local_confirmation(p: &Proposal) -> Self {
        Self(p.clone())
    }
}
pub fn validate(
    t: &mut Timeline,
    p: &Proposal,
    now: Surface,
    uncovered: bool,
    consent: Option<Consent>,
) -> Option<(i32, i32)> {
    if !t.armed(p.stamp)
        || !uncovered
        || now != p.surface
        || now.scope != t.scope
        || now.foreground == 0
        || now.pid == 0
        || now.process_start == 0
        || t.stamp().ms.checked_sub(p.stamp.ms)? > 1500
    {
        return None;
    }
    if let Scope::Window { hwnd, pid } = now.scope
        && (hwnd != now.foreground || pid != now.pid)
    {
        return None;
    }
    if p.risk != Risk::Ordinary && !t.skip_review() && !consent.is_some_and(|c| c.0 == *p) {
        return None;
    }
    if let Some(s) = &p.text
        && !t.literal(s)
    {
        return None;
    }
    let point = now.map(p.point.0, p.point.1)?;
    t.consume(p.id).then_some(point)
}

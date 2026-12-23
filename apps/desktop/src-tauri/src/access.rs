//! The UIA worker is read-only. COM elements stay on a single MTA thread.
//! A late or stuck provider can never send input, even after cancellation.
use crate::native_input::Geometry;
use flow_core::{
    automation::{Kind, Point, Result},
    guard::Surface,
    local::{self, AMBIGUOUS, Action, Bounds, CHANGED, MISSING, PASSWORD, Target},
};
use std::{
    sync::{OnceLock, mpsc},
    time::Duration,
};
use tokio::sync::oneshot;
use windows::Win32::{
    Foundation::{HWND, POINT},
    System::{Com::*, Ole::*, Variant::VARIANT},
    UI::{Accessibility::*, WindowsAndMessaging::GetCursorPos},
};
use zeroize::Zeroizing;

const UIA: &str = "窗口没有响应辅助功能查询，请改用可访问的窗口";
const FOCUS: &str = "请先让目标输入框获得焦点";
const LIMITED: &str = "当前输入框不支持安全复核，请手动输入";
#[cfg(test)]
#[path = "../tests/support/desktop.rs"]
mod desktop_fixture;
#[cfg(test)]
#[path = "../tests/support/accessibility.rs"]
mod fixture;
type Element = IUIAutomationElement;

struct Array(*mut SAFEARRAY);
impl Drop for Array {
    fn drop(&mut self) {
        unsafe {
            let _ = SafeArrayDestroy(self.0);
        }
    }
}

fn id(element: &Element) -> Result<Vec<i32>> {
    unsafe {
        let ptr = element.GetRuntimeId().map_err(|_| UIA)?;
        if ptr.is_null() {
            return Err(UIA);
        }
        let a = Array(ptr);
        if SafeArrayGetDim(a.0) != 1 || SafeArrayGetElemsize(a.0) != size_of::<i32>() as u32 {
            return Err(UIA);
        }
        let lo = SafeArrayGetLBound(a.0, 1).map_err(|_| UIA)?;
        let hi = SafeArrayGetUBound(a.0, 1).map_err(|_| UIA)?;
        if !(0..64).contains(&hi.saturating_sub(lo)) {
            return Err(UIA);
        }
        (lo..=hi)
            .map(|i| {
                let mut n = 0i32;
                SafeArrayGetElement(a.0, &i, (&mut n as *mut i32).cast()).map_err(|_| UIA)?;
                Ok(n)
            })
            .collect()
    }
}

struct Client(IUIAutomation2);
impl Client {
    fn open() -> Result<Self> {
        unsafe {
            let u: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).map_err(|_| UIA)?;
            u.SetConnectionTimeout(900).map_err(|_| UIA)?;
            u.SetTransactionTimeout(900).map_err(|_| UIA)?;
            Ok(Self(u))
        }
    }

    fn by(&self, key: UIA_PROPERTY_ID, value: VARIANT) -> Result<IUIAutomationCondition> {
        unsafe { self.0.CreatePropertyCondition(key, &value) }.map_err(|_| UIA)
    }

    fn named_like(&self, part: &str) -> Result<IUIAutomationCondition> {
        unsafe {
            self.0.CreatePropertyConditionEx(
                UIA_NamePropertyId,
                &VARIANT::from(part),
                PropertyConditionFlags(
                    PropertyConditionFlags_IgnoreCase.0 | PropertyConditionFlags_MatchSubstring.0,
                ),
            )
        }
        .map_err(|_| UIA)
    }

    // Never search from the desktop root. Use provider-side filtering.
    fn find(
        &self,
        root: &Element,
        condition: &IUIAutomationCondition,
        max: i32,
    ) -> Result<Vec<Element>> {
        unsafe {
            let found = root
                .FindAll(TreeScope_Descendants, condition)
                .map_err(|_| UIA)?;
            let n = found.Length().map_err(|_| UIA)?;
            if !(0..=max).contains(&n) {
                return Err(AMBIGUOUS);
            }
            (0..n)
                .map(|i| found.GetElement(i).map_err(|_| UIA))
                .collect()
        }
    }

    // A page can expose a fake tab strip. For browser operations only the
    // browser's own controls outside every document are eligible.
    fn child_of(&self, element: &Element, ancestor: &Element, chrome: bool) -> bool {
        unsafe {
            let Ok(walker) = self.0.RawViewWalker() else {
                return false;
            };
            let mut current = element.clone();
            for _ in 0..48 {
                if self
                    .0
                    .CompareElements(&current, ancestor)
                    .is_ok_and(|b| b.as_bool())
                {
                    return true;
                }
                let Ok(role) = current.CurrentControlType() else {
                    return false;
                };
                if chrome && role == UIA_DocumentControlTypeId {
                    return false;
                }
                if role == UIA_WindowControlTypeId {
                    return false;
                }
                let Ok(parent) = walker.GetParentElement(&current) else {
                    return false;
                };
                current = parent;
            }
            false
        }
    }

    fn named(&self, root: &Element, target: &Target) -> Result<Element> {
        let condition = match target {
            Target::Named(name) | Target::Button(name) | Target::Field(name) => {
                self.by(UIA_NamePropertyId, VARIANT::from(name.as_str()))?
            }
            Target::Focused => self.by(UIA_HasKeyboardFocusPropertyId, VARIANT::from(true))?,
            _ => return Err(MISSING),
        };
        let mut candidate = None;
        for e in self.find(root, &condition, 32)? {
            let role = unsafe { e.CurrentControlType() }.map_err(|_| UIA)?;
            let allowed = if matches!(target, Target::Field(_) | Target::Focused) {
                role == UIA_EditControlTypeId
            } else if matches!(target, Target::Button(_)) {
                role == UIA_ButtonControlTypeId
            } else {
                [
                    UIA_ButtonControlTypeId,
                    UIA_CheckBoxControlTypeId,
                    UIA_EditControlTypeId,
                    UIA_HyperlinkControlTypeId,
                    UIA_MenuItemControlTypeId,
                    UIA_RadioButtonControlTypeId,
                    UIA_TabItemControlTypeId,
                    UIA_ListItemControlTypeId,
                    UIA_TreeItemControlTypeId,
                    UIA_ComboBoxControlTypeId,
                ]
                .contains(&role)
            };
            if !allowed || !usable(&e)? {
                continue;
            }
            if candidate.is_some() {
                return Err(AMBIGUOUS);
            }
            candidate = Some(e);
        }
        candidate.ok_or(if *target == Target::Focused {
            FOCUS
        } else {
            MISSING
        })
    }

    fn tabs(&self, root: &Element) -> Result<(Tabs, Element)> {
        let condition = self.by(
            UIA_ControlTypePropertyId,
            VARIANT::from(UIA_TabItemControlTypeId.0),
        )?;
        let mut tabs = Tabs::default();
        let mut selected = None;
        for e in self.find(root, &condition, 256)? {
            if !self.child_of(&e, root, true) {
                continue;
            }
            let rid = id(&e)?;
            if selection(&e) == Some(true) {
                if selected.is_some() {
                    return Err(AMBIGUOUS);
                }
                tabs.active = rid.clone();
                selected = Some(e);
            }
            tabs.ids.push(rid);
        }
        let selected = selected.ok_or(local::NO_TAB)?;
        Ok((tabs, selected))
    }

    fn plus(&self, root: &Element) -> Result<Option<Element>> {
        let zh = self.named_like("标签")?;
        let en = self.named_like("tab")?;
        let label = unsafe { self.0.CreateOrCondition(&zh, &en) }.map_err(|_| UIA)?;
        let role = self.by(
            UIA_ControlTypePropertyId,
            VARIANT::from(UIA_ButtonControlTypeId.0),
        )?;
        let cond = unsafe { self.0.CreateAndCondition(&role, &label) }.map_err(|_| UIA)?;
        let mut button = None;
        for e in self.find(root, &cond, 48)? {
            if !self.child_of(&e, root, true) || !usable(&e)? {
                continue;
            }
            let name = unsafe { e.CurrentName() }.map_err(|_| UIA)?.to_string();
            if !local::plus_name(&name) {
                continue;
            }
            if button.is_some() {
                return Err(AMBIGUOUS);
            }
            button = Some(e);
        }
        Ok(button)
    }

    fn page(&self, root: &Element) -> Result<Element> {
        let role = self.by(
            UIA_ControlTypePropertyId,
            VARIANT::from(UIA_DocumentControlTypeId.0),
        )?;
        let mut page = None;
        for e in self.find(root, &role, 16)? {
            if !usable(&e)? {
                continue;
            }
            if page.is_some() {
                return Err(AMBIGUOUS);
            }
            page = Some(e);
        }
        Ok(page.unwrap_or_else(|| root.clone()))
    }

    fn practice_count(&self, root: &Element) -> Option<u32> {
        let prefix = "Flowdive 练习计数 ";
        let cond = self.named_like(prefix).ok()?;
        let list = self.find(root, &cond, 4).ok()?;
        let mut value = None;
        for e in list {
            if !usable(&e).ok()? {
                continue;
            }
            let name = unsafe { e.CurrentName() }.ok()?.to_string();
            let n = name.strip_prefix(prefix)?.parse::<u32>().ok()?;
            if value.is_some_and(|v| v != n) {
                return None;
            }
            value = Some(n);
        }
        value
    }
}

#[derive(Default, Clone, PartialEq, Eq)]
struct Tabs {
    ids: Vec<Vec<i32>>,
    active: Vec<i32>,
}
impl Tabs {
    fn one_more(&self, new: &Self) -> bool {
        new.ids.len() == self.ids.len() + 1
            && !self.ids.contains(&new.active)
            && new.ids.contains(&new.active)
            && self.ids.iter().all(|i| new.ids.contains(i))
    }
}

fn usable(e: &Element) -> Result<bool> {
    unsafe {
        if !e.CurrentIsEnabled().map_err(|_| UIA)?.as_bool()
            || e.CurrentIsOffscreen().map_err(|_| UIA)?.as_bool()
        {
            return Ok(false);
        }
        if e.CurrentIsPassword().map_err(|_| UIA)?.as_bool() {
            return Err(PASSWORD);
        }
    }
    Ok(true)
}
fn selection(e: &Element) -> Option<bool> {
    unsafe {
        let p = e
            .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
            .ok()?;
        Some(p.CurrentIsSelected().ok()?.as_bool())
    }
}
fn toggle(e: &Element) -> Option<i32> {
    unsafe {
        let p = e
            .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
            .ok()?;
        Some(p.CurrentToggleState().ok()?.0)
    }
}
fn scroll(e: &Element) -> Option<i32> {
    unsafe {
        let p = e
            .GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId)
            .ok()?;
        let v = p.CurrentVerticalScrollPercent().ok()?;
        (0.0..=100.0)
            .contains(&v)
            .then_some((v * 10000.0).round() as i32)
    }
}
const SELECTION: &str = "请先取消选区并放好插入点，不会覆盖原文";
fn insertion_point(e: &Element) -> Result<()> {
    unsafe {
        let p = e
            .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            .map_err(|_| SELECTION)?;
        let ranges = p.GetSelection().map_err(|_| SELECTION)?;
        if ranges.Length().map_err(|_| SELECTION)? != 1 {
            return Err(SELECTION);
        }
        let caret = ranges.GetElement(0).map_err(|_| SELECTION)?;
        if caret
            .CompareEndpoints(
                TextPatternRangeEndpoint_Start,
                &caret,
                TextPatternRangeEndpoint_End,
            )
            .map_err(|_| SELECTION)?
            != 0
        {
            return Err(SELECTION);
        }
        Ok(())
    }
}
fn value(e: &Element, phase: Phase) -> Result<Zeroizing<String>> {
    unsafe {
        if !usable(e)?
            || e.CurrentControlType().map_err(|_| LIMITED)? != UIA_EditControlTypeId
            || !e.CurrentHasKeyboardFocus().map_err(|_| LIMITED)?.as_bool()
        {
            return Err(FOCUS);
        }
        if local::credential(&e.CurrentName().map_err(|_| LIMITED)?.to_string()) {
            return Err(PASSWORD);
        }
        let p = e
            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .map_err(|_| LIMITED)?;
        if p.CurrentIsReadOnly().map_err(|_| LIMITED)?.as_bool() {
            return Err(LIMITED);
        }
        let text = p.CurrentValue().map_err(|_| LIMITED)?;
        if text.len() > 4096 {
            return Err(LIMITED);
        }
        // Verify the existing selection before typing. An insertion can be
        // checked afterwards, but overwriting selected content is irreversible.
        if phase != Phase::After && !text.is_empty() {
            insertion_point(e)?;
        }
        Ok(Zeroizing::new(text.to_string()))
    }
}

/// This never crosses the IPC boundary. In particular, field contents are
/// used only for a single before/after comparison and are never logged.
#[derive(PartialEq, Eq)]
pub struct Observation {
    pub point: Point,
    pub shortcut: bool,
    identity: Vec<i32>,
    bounds: Bounds,
    role: i32,
    focused: bool,
    selection: Option<bool>,
    toggle: Option<i32>,
    scroll: Option<i32>,
    text: Option<Zeroizing<String>>,
    tabs: Option<Tabs>,
    count: Option<u32>,
}
impl Observation {
    pub fn same_element(&self, other: &Self) -> bool {
        self.identity == other.identity && self.role == other.role && self.bounds == other.bounds
    }
    pub fn verified(&self, after: &Self, action: &Action) -> bool {
        if action.target == Target::BrowserTab {
            return self
                .tabs
                .as_ref()
                .zip(after.tabs.as_ref())
                .is_some_and(|(a, b)| a.one_more(b));
        }
        if !self.same_element(after) {
            return false;
        }
        match action.step.kind {
            Kind::Type => {
                after.focused
                    && self
                        .text
                        .as_deref()
                        .zip(after.text.as_deref())
                        .is_some_and(|(a, b)| local::inserted(a, b, &action.step.text))
            }
            Kind::Click | Kind::DoubleClick => {
                if let Some(before) = self.count {
                    let expected = if action.step.kind == Kind::DoubleClick {
                        2
                    } else {
                        1
                    };
                    return before
                        .checked_add(expected)
                        .is_some_and(|n| after.count == Some(n));
                }
                if self.role == UIA_EditControlTypeId.0 {
                    return after.focused;
                }
                self.selection
                    .zip(after.selection)
                    .is_some_and(|(a, b)| !a && b)
                    || self.toggle.zip(after.toggle).is_some_and(|(a, b)| a != b)
            }
            Kind::ScrollDown => self.scroll.zip(after.scroll).is_some_and(|(a, b)| b > a),
            Kind::ScrollUp => self.scroll.zip(after.scroll).is_some_and(|(a, b)| b < a),
            Kind::Move => {
                let mut cursor = POINT::default();
                unsafe { GetCursorPos(&mut cursor) }.is_ok()
                    && self.bounds.contains((cursor.x, cursor.y))
            }
            _ => false,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Locate,
    Recheck,
    After,
}
impl Client {
    fn read(&self, g: Geometry, action: &Action, phase: Phase) -> Result<Observation> {
        g.local_allowed()?;
        if action.target == Target::BrowserTab && !g.browser() {
            return Err(local::NOT_BROWSER);
        }
        let (observation, element) = self.observe_window(g.surface, action, phase)?;
        if phase == Phase::Recheck {
            let pixel = g.pixel(observation.point)?;
            if !g.exposed(pixel) {
                return Err(CHANGED);
            }
            self.check_hit(&element, pixel)?;
        }
        if !g.current() {
            return Err(CHANGED);
        }
        Ok(observation)
    }
    fn check_hit(&self, e: &Element, pixel: (i32, i32)) -> Result<()> {
        let hit = unsafe {
            self.0.ElementFromPoint(POINT {
                x: pixel.0,
                y: pixel.1,
            })
        }
        .map_err(|_| CHANGED)?;
        if !self.child_of(&hit, e, false) {
            return Err("落点被其他控件遮挡，未操作");
        }
        Ok(())
    }
    // This part reads only an already identified window. Its observations
    // never grant permission to operate. read() also enforces OS foreground,
    // process privileges, geometry, browser identity and occlusion.
    fn observe_window(
        &self,
        surface: Surface,
        action: &Action,
        phase: Phase,
    ) -> Result<(Observation, Element)> {
        let hwnd = HWND(surface.foreground as _);
        let root = unsafe { self.0.ElementFromHandle(hwnd) }.map_err(|_| UIA)?;
        if unsafe { root.CurrentProcessId() }.map_err(|_| UIA)? as u32 != surface.pid {
            return Err(CHANGED);
        }
        let mut shortcut = false;
        let mut tabs = None;
        let e = match &action.target {
            Target::BrowserTab => {
                let (set, selected) = self.tabs(&root)?;
                tabs = Some(set);
                if phase == Phase::After {
                    selected
                } else if action.step.kind == Kind::Hotkey {
                    shortcut = true;
                    selected
                } else if let Some(plus) = self.plus(&root)? {
                    plus
                } else {
                    shortcut = true;
                    selected
                }
            }
            Target::Page => self.page(&root)?,
            target => self.named(&root, target)?,
        };
        if !usable(&e)? {
            return Err(MISSING);
        }
        let rect = unsafe { e.CurrentBoundingRectangle() }.map_err(|_| UIA)?;
        let bounds = Bounds {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        };
        let point = bounds.point(surface)?;
        let role = unsafe { e.CurrentControlType() }.map_err(|_| UIA)?;
        let focused = unsafe { e.CurrentHasKeyboardFocus() }
            .map_err(|_| UIA)?
            .as_bool();
        let text = if action.step.kind == Kind::Type {
            Some(value(&e, phase)?)
        } else {
            None
        };
        let count = if action.step.target == "蓝色按钮" {
            self.practice_count(&root)
        } else {
            None
        };
        let observation = Observation {
            identity: id(&e)?,
            point,
            bounds,
            role: role.0,
            shortcut,
            focused,
            tabs,
            count,
            text,
            selection: selection(&e),
            toggle: toggle(&e),
            scroll: if action.target == Target::Page {
                scroll(&e).or_else(|| scroll(&root))
            } else {
                None
            },
        };
        Ok((observation, e))
    }
}
enum Reply {
    Async(oneshot::Sender<Result<Observation>>),
    Hover(mpsc::SyncSender<Result<Observation>>),
}
struct Request {
    geo: Geometry,
    action: Action,
    phase: Phase,
    serial: u64,
    result: Reply,
}
fn start_worker() -> Option<mpsc::SyncSender<Request>> {
    let (tx, rx) = mpsc::sync_channel::<Request>(1);
    std::thread::Builder::new()
        .name("flow-uia".into())
        .spawn(move || unsafe {
            if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                return;
            }
            if let Ok(client) = Client::open() {
                while let Ok(r) = rx.recv() {
                    if crate::native_input::serial() != r.serial {
                        continue;
                    }
                    match r.result {
                        Reply::Async(tx) if !tx.is_closed() => {
                            let _ = tx.send(client.read(r.geo, &r.action, r.phase));
                        }
                        Reply::Hover(tx) => {
                            let _ = tx.send(client.read(r.geo, &r.action, r.phase));
                        }
                        _ => {}
                    }
                }
            }
            CoUninitialize();
        })
        .ok()?;
    Some(tx)
}
fn request(geo: Geometry, action: &Action, phase: Phase, serial: u64, result: Reply) -> Result<()> {
    static WORKER: OnceLock<Option<mpsc::SyncSender<Request>>> = OnceLock::new();
    let worker = WORKER.get_or_init(start_worker).as_ref().ok_or(UIA)?;
    worker
        .try_send(Request {
            geo,
            action: action.clone(),
            phase,
            serial,
            result,
        })
        .map_err(|_| UIA)
}
pub async fn observe(
    geo: Geometry,
    action: &Action,
    phase: Phase,
    serial: u64,
) -> Result<Observation> {
    let (tx, rx) = oneshot::channel();
    request(geo, action, phase, serial, Reply::Async(tx))?;
    tokio::time::timeout(Duration::from_millis(2300), rx)
        .await
        .map_err(|_| UIA)?
        .map_err(|_| UIA)?
}

/// A hover may reveal a different control in the very same renderer HWND.
/// The input path waits for read-only evidence, never for another actuator.
/// The bar, F8 and takeover hooks remain on their own thread.
pub fn check_hover(
    geo: Geometry,
    action: &Action,
    serial: u64,
    before: &Observation,
) -> Result<()> {
    let (tx, rx) = mpsc::sync_channel(1);
    let deadline = std::time::Instant::now() + Duration::from_millis(500);
    request(geo, action, Phase::Recheck, serial, Reply::Hover(tx))?;
    while std::time::Instant::now() < deadline && crate::native_input::serial() == serial {
        match rx.recv_timeout(Duration::from_millis(15)) {
            Ok(Ok(now)) if &now == before => return Ok(()),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            _ => break,
        }
    }
    Err("悬停后落点不再可靠，未按下鼠标")
}

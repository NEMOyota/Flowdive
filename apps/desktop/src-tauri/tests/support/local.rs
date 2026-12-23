//! Exercise the production offline controller with a controlled Win32 boundary.
use super::*;
use flow_core::{Scope, local::Action, session::Source};
use std::cell::RefCell;

#[derive(Default, Clone, Copy, PartialEq)]
pub enum Scenario {
    #[default]
    Pass,
    Voice,
    Deny,
    Takeover,
    Speak,
    Stop,
    Superseded,
    ReadOnly,
    MissingIdentity,
    NoF8,
    Changed,
    Duplicate,
    Occluded,
    Unverified,
    Shortcut,
    NoFallback,
    ChangedField,
    SerialDuringRead,
    ChooseOther,
    BeforeSend,
    Partial,
    HoverPopup,
    HoverTakeover,
    ColdStart,
    NeverLoaded,
    ReviewOff,
}
thread_local! {
    pub static CASE:Cell<Scenario>=const{Cell::new(Scenario::Pass)};
    static LOOKUPS:Cell<usize>=const{Cell::new(0)};
    pub static STEPS:RefCell<Vec<Step>>=const{RefCell::new(vec![])};
}
#[derive(Clone, Copy, PartialEq)]
pub enum Phase {
    Locate,
    Recheck,
    After,
}
#[derive(PartialEq)]
pub struct Observation {
    pub point: Point,
    pub shortcut: bool,
    id: u16,
}
impl Observation {
    pub fn same_element(&self, other: &Self) -> bool {
        self.id == other.id
    }
    pub fn verified(&self, other: &Self, _: &Action) -> bool {
        self.same_element(other)
            && !matches!(CASE.get(), Scenario::Unverified | Scenario::NoFallback)
    }
}
pub fn check_hover(
    _: native_input::Geometry,
    _: &Action,
    serial: u64,
    _: &Observation,
) -> Result<()> {
    assert_eq!(serial, native_input::serial());
    match CASE.get() {
        Scenario::HoverPopup => return Err("hover changed the target"),
        Scenario::HoverTakeover => GENERATION.set(serial + 1),
        _ => {}
    }
    Ok(())
}
pub async fn observe(
    _: native_input::Geometry,
    action: &Action,
    phase: Phase,
    serial: u64,
) -> Result<Observation> {
    assert_eq!(serial, native_input::serial());
    use Scenario::*;
    let case = CASE.get();
    if phase == Phase::Locate {
        LOOKUPS.set(LOOKUPS.get() + 1);
        if case == NeverLoaded || (case == ColdStart && LOOKUPS.get() < 3) {
            return Err(flow_core::local::MISSING);
        }
    }
    if phase == Phase::Locate && case == Duplicate {
        return Err(flow_core::local::AMBIGUOUS);
    }
    if phase == Phase::Recheck {
        match case {
            Occluded => return Err("遮挡"),
            SerialDuringRead => {
                GENERATION.set(serial + 1);
            }
            _ => {}
        }
    }
    let id = if (phase == Phase::Recheck && case == Changed)
        || (case == ChangedField && action.step.kind == Kind::Type)
    {
        2
    } else {
        1
    };
    Ok(Observation {
        point: [500, 500],
        shortcut: matches!(case, Shortcut | NoFallback),
        id,
    })
}

async fn exercise_local(text: &str, case: Scenario, expected: usize) {
    use Scenario::*;
    SENT.set(0);
    LOOKUPS.set(0);
    GENERATION.set(1);
    CASE.set(case);
    STEPS.with_borrow_mut(Vec::clear);
    let mut clock = Timeline::default();
    clock.select(Scope::Window { hwnd: 10, pid: 22 });
    assert!(clock.start(true, true));
    clock.microphone(true);
    assert!(clock.set_skip_review(matches!(case, ReviewOff | SerialDuringRead)));
    let mut memory = flow_core::session::SessionManager::default();
    let (intent, source) = if case == Voice {
        let start = clock.record(Event::VoiceStart).unwrap();
        memory.start_recognition(start, Source::WindowsSpeech);
        clock.record(Event::VoiceEnd);
        (
            clock.record(Event::Transcript(text.into())).unwrap(),
            Source::WindowsSpeech,
        )
    } else {
        (
            clock.record(Event::Typed(text.into())).unwrap(),
            Source::Typed,
        )
    };
    memory.record(intent, source, text);
    let app = Arc::new(shell::App {
        inner: Mutex::new(shell::Inner {
            clock,
            memory,
            automation: case != ReadOnly,
            hotkey: case != NoF8,
            raw: true,
            selected_instance: (case != MissingIdentity).then_some(3),
            diag: Default::default(),
            review: None,
            bar: 1,
            busy: false,
            status: String::new(),
        }),
        priority: Default::default(),
    });
    let reviewed = Cell::new(0);
    let reviews = async {
        loop {
            sleep(Duration::from_millis(5)).await;
            let mut i = app.lock();
            if let Some(r) = i.review.take() {
                assert!(!i.clock.skip_review());
                assert_eq!(r.proposal.id, r.id);
                assert_eq!(r.proposal.surface.scope, i.clock.scope);
                assert_eq!(r.proposal.surface.process_start, 3);
                reviewed.set(reviewed.get() + 1);
                if matches!(case, Shortcut | NoFallback) {
                    assert!(r.label.contains("ctrl+t"));
                }
                match case {
                    Deny => continue,
                    Takeover => GENERATION.set(2),
                    Speak => {
                        i.clock.record(Event::VoiceStart);
                    }
                    Stop => i.clock.stop(),
                    ChooseOther => i.clock.select(Scope::Window { hwnd: 11, pid: 23 }),
                    Superseded => {
                        i.clock.record(Event::Typed("暂停".into()));
                    }
                    _ => {}
                }
                let _ = r.accept.send(Consent::from_local_confirmation(&r.proposal));
            }
        }
    };
    let handled = tokio::select! {
        _=reviews=>unreachable!(),
        value=driver::handle(&app,None,intent,native_input::serial())=>value
    };
    assert!(handled);
    assert_eq!(SENT.get(), expected);
    match case {
        ColdStart => assert_eq!(LOOKUPS.get(), 3),
        NeverLoaded => assert_eq!(LOOKUPS.get(), 4),
        Duplicate | NoFallback | Unverified => assert_eq!(LOOKUPS.get(), 1),
        _ => {}
    }
    let steps = STEPS.take();
    assert_eq!(steps.len(), expected);
    assert!(!app.lock().clock.armed(intent));
    if case == ReviewOff {
        assert_eq!(reviewed.get(), 0);
    }
    if matches!(case, Pass | Voice | Shortcut | ReviewOff | ColdStart) {
        assert!(app.lock().status.contains("已完成") || app.lock().status.contains("已核实"));
        assert!(!app.lock().busy);
        if case != ReviewOff {
            assert_eq!(reviewed.get(), expected);
        }
    }
    if matches!(case, Unverified | NoFallback) {
        assert_eq!(app.lock().status, flow_core::local::UNVERIFIED);
    }
    if case == Shortcut {
        assert_eq!(steps[0].combo, "ctrl+t");
    }
    if expected == 2 {
        assert_eq!(steps[0].kind, Kind::Click);
        assert_eq!(steps[1].kind, Kind::Type);
        assert_eq!(steps[1].text, "小雨 7🌦");
    }
}
macro_rules! local {
    ($name:ident,$case:ident,$expected:literal,$text:literal) => {
        #[tokio::test]
        async fn $name() {
            timeout(
                Duration::from_secs(5),
                exercise_local($text, Scenario::$case, $expected),
            )
            .await
            .unwrap();
        }
    };
    ($name:ident,$case:ident,$expected:literal) => {
        local!($name, $case, $expected, "点击蓝色按钮");
    };
}
local!(button, Pass, 1);
local!(spoken_request, Voice, 1);
local!(cancel_at_confirmation, Deny, 0);
local!(user_move, Takeover, 0);
local!(speaking_freezes, Speak, 0);
local!(emergency_stop, Stop, 0);
local!(changed_scope, ChooseOther, 0);
local!(new_instruction, Superseded, 0);
local!(disabled, ReadOnly, 0);
local!(no_selected_process, MissingIdentity, 0);
local!(unregistered_hotkey, NoF8, 0);
local!(swapped_element, Changed, 0);
local!(not_unique, Duplicate, 0);
local!(overlaid, Occluded, 0);
local!(popup_after_hover, HoverPopup, 0);
local!(takeover_after_hover, HoverTakeover, 0);
local!(cold_accessibility_tree_is_read_again, ColdStart, 1);
local!(missing_target_stops_after_bounded_reads, NeverLoaded, 0);
local!(no_replay, Unverified, 1);
local!(verified_browser_fallback, Shortcut, 1, "新建标签页");
local!(
    explicit_tab_shortcut_remains_a_shortcut,
    Shortcut,
    1,
    "按下 Ctrl+T"
);
local!(
    unverified_shortcut_is_never_followed_by_click,
    NoFallback,
    1,
    "点击➕号，新开一个浏览器"
);
local!(
    literal_input_after_verified_focus,
    Pass,
    2,
    "点击练习姓名框并输入「小雨 7🌦」"
);
local!(
    other_field_never_gets_text,
    ChangedField,
    1,
    "点击练习姓名框并输入「小雨」"
);
local!(skip_still_rechecks_interruption, SerialDuringRead, 0);
local!(partial_send_no_retry, Partial, 1);
local!(authorized_session_skips_confirmation, ReviewOff, 1);
local!(no_action_on_vague_target, BeforeSend, 0, "点击加号");

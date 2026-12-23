//! Exercise the shipped controller, replacing only the OS, media and SSH boundaries.
use flow_core::{
    Event, Timeline,
    automation::*,
    guard::{Consent, Surface},
    wire::Service,
};
use std::{
    cell::Cell,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::watch,
    time::{sleep, timeout},
};
#[path = "support/local.rs"]
mod access;
#[path = "../src/driver.rs"]
mod driver;
#[path = "../src/local_driver.rs"]
mod local_driver;
#[cfg(windows)]
#[path = "../src/pcm.rs"]
mod pcm;
#[cfg(windows)]
#[path = "support/workstation.rs"]
mod workstation;
thread_local! {
 static SENT:Cell<usize>=const{Cell::new(0)};
 static GENERATION:Cell<u64>=const{Cell::new(1)};
}
mod native_input {
    use super::*;
    pub fn serial() -> u64 {
        GENERATION.get()
    }
    pub fn reviewing(_: bool) {}
    pub const CHANGED: &str = "changed";
    #[derive(Clone, Copy, PartialEq)]
    pub struct Geometry {
        pub surface: Surface,
    }
    pub fn selected(scope: flow_core::Scope, start: u64) -> Option<Geometry> {
        assert!(matches!(
            scope,
            flow_core::Scope::Window { hwnd: 10, pid: 22 }
        ));
        assert_eq!(start, 3);
        Some(Geometry {
            surface: Surface {
                scope,
                left: -1000,
                top: 0,
                width: 1000,
                height: 700,
                dpi: 144,
                foreground: 10,
                pid: 22,
                process_start: start,
                roi: 0,
            },
        })
    }
    impl Geometry {
        pub fn local_allowed(&self) -> Result<()> {
            Ok(())
        }
        pub fn inspect_local(&self, step: &Step, point: Point) -> Result<(String, bool)> {
            self.inspect(step, point)
        }
        pub fn pixel(&self, p: Point) -> Result<(i32, i32)> {
            self.surface.map(p[0], p[1]).ok_or(CHANGED)
        }
        pub fn inspect(&self, _: &Step, _: Point) -> Result<(String, bool)> {
            Ok((String::new(), false))
        }
    }
    pub fn dispatch_checked(
        step: &Step,
        g: Geometry,
        pos: (i32, i32),
        end: Option<(i32, i32)>,
        live: impl Fn() -> bool,
        after_move: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        assert!(live());
        if matches!(
            step.kind,
            Kind::Click | Kind::DoubleClick | Kind::RightClick | Kind::ScrollUp | Kind::ScrollDown
        ) {
            after_move()?;
            if !live() {
                return Err(CHANGED);
            }
        }
        dispatch(step, g, pos, end, live)
    }
    pub fn dispatch(
        step: &Step,
        g: Geometry,
        pos: (i32, i32),
        _end: Option<(i32, i32)>,
        live: impl Fn() -> bool,
    ) -> Result<()> {
        assert!(live());
        #[cfg(windows)]
        if workstation::is_fixture(g.surface) {
            workstation::record_mock_click(step, pos)?;
            return Ok(());
        }
        assert_eq!(pos, (-500, 350));
        SENT.set(SENT.get() + 1);
        if matches!(g.surface.scope, flow_core::Scope::Window { .. }) {
            access::STEPS.with_borrow_mut(|steps| steps.push(step.clone()));
            if access::CASE.get() == access::Scenario::Partial {
                return Err("partial");
            }
        }
        Ok(())
    }
}
mod capture {
    use super::*;
    #[derive(Clone)]
    pub struct Frame {
        pub at: flow_core::Stamp,
        pub revision: u64,
        pub geo: Option<native_input::Geometry>,
        pub jpeg: Vec<u8>,
        pub rgb: Vec<u8>,
        pub dims: (usize, usize),
    }
}
mod bar {
    pub struct Placement;
    pub async fn make_room(_: (i32, i32), _: Option<(i32, i32)>) -> super::Result<Placement> {
        Ok(Placement)
    }
    pub fn redraw(_: isize) {}
}
#[derive(Clone, Copy, PartialEq)]
enum Case {
    Pass,
    FollowUp,
    Deny,
    Changed,
    Disagree,
    Auto,
    Retry,
    CoarseOffset,
    NoLocal,
    AutoTakeover,
    AutoStop,
    AutoVoice,
    AutoChanged,
    AutoUnverified,
    BadReviewOnce,
    BadReviewTwice,
    BadAfterDispatch,
    Unchanged,
    DifferentAction,
    Human,
    Stop,
    Speak,
    Unverified,
    ReadOnly,
    NoHotkey,
}
mod shell {
    use super::*;
    pub struct App {
        pub inner: Mutex<Inner>,
        pub priority: tokio::sync::Notify,
    }
    impl App {
        pub fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
            self.inner.lock().unwrap()
        }
    }
    pub struct Inner {
        pub clock: Timeline,
        pub selected_instance: Option<u64>,
        pub memory: flow_core::session::SessionManager,
        pub automation: bool,
        pub hotkey: bool,
        pub raw: bool,
        pub diag: flow_core::echo::Diagnostics,
        pub review: Option<driver::Review>,
        pub bar: isize,
        pub busy: bool,
        pub status: String,
    }
    impl Inner {
        pub fn clear_review(&mut self) {
            self.review = None;
        }
        pub fn notice(&mut self, t: impl Into<String>) {
            self.status = t.into()
        }
    }
    pub struct Connection {
        pub case: Case,
        pub calls: Mutex<Vec<Service>>,
        #[cfg(windows)]
        pub live: Option<Arc<flow_transport::Connection>>,
    }
    impl Connection {
        pub async fn infer(
            &self,
            s: Service,
            image: &[u8],
            role: &str,
            prompt: &str,
            _limit: u32,
        ) -> Result<String> {
            #[cfg(windows)]
            if let Some(link) = &self.live {
                self.calls.lock().unwrap().push(s);
                let result = link.infer(s, image, role, prompt, _limit).await;
                workstation::trace_inference(role, &result);
                return result;
            }
            if s == Service::Planner {
                assert!(prompt.contains("screen_trajectory"));
                if self.case == Case::FollowUp {
                    for item in [
                        "按第二个帮我打开",
                        "第二个是练习按钮",
                        "比较两个方案",
                        "Paraformer",
                    ] {
                        assert!(prompt.contains(item));
                    }
                } else {
                    assert!(prompt.contains("点击练习按钮"));
                }
                if role == VERIFY {
                    assert!(prompt.contains("已派发，效果待核实"))
                }
            } else {
                assert!(!prompt.contains("screen_trajectory"))
            }
            let n = {
                let mut calls = self.calls.lock().unwrap();
                calls.push(s);
                calls.len()
            };
            match role {
                PLAN if self.case == Case::DifferentAction => {
                    Ok(r#"{"kind":"double_click","target":"练习按钮"}"#.into())
                }
                PLAN if (self.case == Case::BadReviewOnce && n == 1)
                    || self.case == Case::BadReviewTwice
                    || (self.case == Case::BadAfterDispatch && SENT.get() > 0) =>
                {
                    Ok(r#"{"kind":"click","target":"练习按钮","review":"false"}"#.into())
                }
                PLAN => Ok(if SENT.get() == 0 {
                    r#"{"kind":"click","target":"练习按钮"}"#
                } else {
                    r#"{"kind":"done"}"#
                }
                .into()),
                OWL => {
                    assert!(image.starts_with(&[255, 216]));
                    let first_local = if self.case == Case::BadReviewOnce {
                        4
                    } else {
                        3
                    };
                    assert_eq!(prompt.contains("局部放大图"), n >= first_local);
                    let p = match self.case {
                        Case::Disagree if n >= 4 => "[520,500]",
                        Case::Retry if n == 4 => "[520,500]",
                        Case::NoLocal if n >= 3 => "NONE",
                        Case::CoarseOffset if n == 2 => "[520,500]",
                        _ => "[500,500]",
                    };
                    if n == 3
                        && matches!(
                            self.case,
                            Case::AutoTakeover
                                | Case::AutoStop
                                | Case::AutoVoice
                                | Case::AutoChanged
                        )
                    {
                        sleep(Duration::from_millis(60)).await;
                    }
                    Ok(p.into())
                }
                VERIFY => {
                    assert_eq!(image, [1]);
                    Ok(
                        if matches!(self.case, Case::Unverified | Case::AutoUnverified) {
                            r#"{"verified":false}"#
                        } else {
                            r#"{"verified":true}"#
                        }
                        .into(),
                    )
                }
                _ => panic!("unexpected model"),
            }
        }
    }
}
async fn exercise(case: Case) {
    SENT.set(0);
    let mut clock = Timeline::default();
    assert!(clock.start(true, true));
    clock.microphone(true);
    let automatic = matches!(
        case,
        Case::Auto
            | Case::Retry
            | Case::CoarseOffset
            | Case::NoLocal
            | Case::AutoTakeover
            | Case::AutoStop
            | Case::AutoVoice
            | Case::AutoChanged
            | Case::AutoUnverified
    );
    assert!(clock.set_skip_review(automatic));
    let mut memory = flow_core::session::SessionManager::default();
    let text = if case == Case::FollowUp {
        let start = clock.record(Event::VoiceStart).unwrap();
        memory.voice_start(start);
        clock.record(Event::VoiceEnd);
        let phrase = "比较两个方案";
        let heard = clock.record(Event::Transcript(phrase.into())).unwrap();
        memory.record(heard, flow_core::session::Source::Paraformer, phrase);
        memory.spoken(heard.utterance, "第一个是帮助，第二个是练习按钮", true);
        "按第二个帮我打开"
    } else if case == Case::BadAfterDispatch {
        "点击练习按钮，然后检查页面"
    } else {
        "点击练习按钮"
    };
    let intent = clock.record(Event::Typed(text.into())).unwrap();
    memory.record(intent, flow_core::session::Source::Typed, text);
    let app = Arc::new(shell::App {
        inner: Mutex::new(shell::Inner {
            clock,
            selected_instance: None,
            memory,
            automation: case != Case::ReadOnly,
            hotkey: case != Case::NoHotkey,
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
        case,
        calls: Default::default(),
        #[cfg(windows)]
        live: None,
    });
    let (tx, rx) = watch::channel(None);
    let fixture = async {
        let mut revision = 1;
        loop {
            sleep(Duration::from_millis(12)).await;
            let mut i = app.lock();
            if automatic && conn.calls.lock().unwrap().len() == 3 && revision == 1 {
                match case {
                    Case::AutoTakeover => GENERATION.set(GENERATION.get() + 1),
                    Case::AutoStop => i.clock.stop(),
                    Case::AutoVoice => {
                        i.clock.record(Event::VoiceStart);
                    }
                    Case::AutoChanged => revision += 1,
                    _ => {}
                }
            }
            if let Some(r) = i.review.take() {
                assert!(!automatic, "unexpected interactive review");
                assert_eq!(r.id, r.proposal.id);
                assert!(r.label.contains("练习按钮"));
                match case {
                    Case::Deny => drop(r),
                    Case::Human => GENERATION.set(GENERATION.get() + 1),
                    Case::Speak => {
                        i.clock.record(Event::VoiceStart);
                    }
                    Case::Stop => i.clock.stop(),
                    _ => {
                        if case == Case::Changed {
                            revision += 1
                        }
                        assert!(
                            r.accept
                                .send(Consent::from_local_confirmation(&r.proposal))
                                .is_ok()
                        );
                    }
                }
            }
            let surface = Surface {
                scope: i.clock.scope,
                left: -1000,
                top: 0,
                width: 1000,
                height: 700,
                dpi: 144,
                foreground: 10,
                pid: 22,
                process_start: 3,
                roi: 1,
            };
            tx.send_replace(Some(capture::Frame {
                at: i.clock.stamp(),
                revision,
                geo: Some(native_input::Geometry { surface }),
                jpeg: vec![if case == Case::Unchanged {
                    0
                } else {
                    SENT.get() as u8
                }],
                dims: (32, 32),
                rgb: vec![0; 3072],
            }));
        }
    };
    let handled = tokio::select! {
    _=fixture=>unreachable!(),
    handled=driver::handle(&app,Some((&conn,&rx)),intent,native_input::serial())=>handled
    };
    assert_eq!(handled, case != Case::ReadOnly);
    let calls = conn.calls.lock().unwrap();
    use Service::*;
    match case {
        Case::Pass | Case::FollowUp | Case::Auto | Case::CoarseOffset => {
            if case == Case::FollowUp {
                assert_eq!(*calls, [Planner, Owl, Owl, Owl, Planner, Planner]);
            } else {
                assert_eq!(*calls, [Planner, Owl, Owl, Owl, Planner]);
            }
            assert!(app.lock().status.contains("复查通过"));
            assert!(
                app.lock()
                    .memory
                    .ledger
                    .completed_steps
                    .back()
                    .unwrap()
                    .contains("复查通过")
            );
        }
        Case::Unverified | Case::AutoUnverified => {
            assert_eq!(*calls, [Planner, Owl, Owl, Owl, Planner])
        }
        Case::ReadOnly | Case::NoHotkey => assert!(calls.is_empty()),
        Case::Disagree => assert_eq!(*calls, [Planner, Owl, Owl, Owl, Owl]),
        Case::Retry => assert_eq!(*calls, [Planner, Owl, Owl, Owl, Owl, Planner]),
        Case::Unchanged => assert_eq!(*calls, [Planner, Owl, Owl, Owl]),
        Case::DifferentAction => assert_eq!(*calls, [Planner]),
        Case::NoLocal => assert_eq!(*calls, [Planner, Owl, Owl, Owl]),
        Case::BadReviewOnce => {
            assert_eq!(*calls, [Planner, Planner, Owl, Owl, Owl, Planner])
        }
        Case::BadReviewTwice => assert_eq!(*calls, [Planner, Planner]),
        Case::BadAfterDispatch => assert_eq!(*calls, [Planner, Owl, Owl, Owl, Planner, Planner]),
        _ => assert_eq!(*calls, [Planner, Owl, Owl]),
    }
    assert_eq!(
        SENT.get(),
        usize::from(matches!(
            case,
            Case::Pass
                | Case::FollowUp
                | Case::Unverified
                | Case::Auto
                | Case::CoarseOffset
                | Case::Retry
                | Case::AutoUnverified
                | Case::BadReviewOnce
                | Case::BadAfterDispatch
                | Case::Unchanged
        ))
    );
    assert!(!app.lock().clock.armed(intent));
}
macro_rules! simulate {
    ($name:ident,$case:ident) => {
        #[tokio::test]
        async fn $name() {
            timeout(Duration::from_secs(4), exercise(Case::$case))
                .await
                .unwrap();
        }
    };
}
simulate!(consent_ground_execute_verify, Pass);
simulate!(read_only, ReadOnly);
simulate!(quoted_review_can_trigger_only_one_new_plan, BadReviewOnce);
simulate!(bad_review_twice_cannot_dispatch, BadReviewTwice);
simulate!(no_replan_on_invalid_review_after_dispatch, BadAfterDispatch);
simulate!(unchanged_screen_is_not_positive_evidence, Unchanged);
simulate!(one_click_cannot_become_double_click, DifferentAction);
simulate!(hotkey_taken, NoHotkey);
simulate!(review_declined, Deny);
simulate!(geometry_changed_during_review, Changed);
simulate!(second_location_differs, Disagree);
simulate!(physical_takeover, Human);
simulate!(emergency_stop, Stop);
simulate!(speech_freeze, Speak);
simulate!(postcondition_failure_never_retries, Unverified);
simulate!(
    spoken_options_then_confirm_ground_and_check_the_second,
    FollowUp
);

simulate!(temporary_mode_skips_review_but_verifies_once, Auto);
simulate!(coarse_point_is_never_clicked, CoarseOffset);
simulate!(disagreement_retries_only_grounding, Retry);
simulate!(no_local_match_never_dispatches, NoLocal);
simulate!(temporary_mode_stops_on_takeover, AutoTakeover);
simulate!(temporary_mode_stops_on_voice, AutoVoice);
simulate!(temporary_mode_stops_on_f8, AutoStop);
simulate!(temporary_mode_stops_on_geometry_change, AutoChanged);
simulate!(
    temporary_mode_never_replays_unverified_click,
    AutoUnverified
);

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
#[path = "../src/driver.rs"]
mod driver;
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
    impl Geometry {
        pub fn pixel(&self, p: Point) -> Result<(i32, i32)> {
            self.surface.map(p[0], p[1]).ok_or(CHANGED)
        }
        pub fn inspect(&self, _: &Step, _: Point) -> Result<(String, bool)> {
            Ok((String::new(), false))
        }
    }
    pub fn dispatch(
        _: &Step,
        _: Geometry,
        pos: (i32, i32),
        _end: Option<(i32, i32)>,
        live: impl Fn() -> bool,
    ) -> Result<()> {
        assert!(live());
        assert_eq!(pos, (-500, 350));
        SENT.set(SENT.get() + 1);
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
    pub fn redraw(_: isize) {}
}
#[derive(Clone, Copy, PartialEq)]
enum Case {
    Pass,
    FollowUp,
    Deny,
    Changed,
    Disagree,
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
    }
    impl Connection {
        pub async fn infer(
            &self,
            s: Service,
            image: &[u8],
            role: &str,
            prompt: &str,
            _: u32,
        ) -> Result<String> {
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
            let mut calls = self.calls.lock().unwrap();
            calls.push(s);
            match role {
                PLAN => Ok(if SENT.get() == 0 {
                    r#"{"kind":"click","target":"练习按钮"}"#
                } else {
                    r#"{"kind":"done"}"#
                }
                .into()),
                OWL => Ok(if self.case == Case::Disagree && calls.len() == 3 {
                    "[5,50]"
                } else {
                    "[500,500]"
                }
                .into()),
                VERIFY => {
                    assert_eq!(image, [1]);
                    Ok(if self.case == Case::Unverified {
                        r#"{"verified":false}"#
                    } else {
                        r#"{"verified":true}"#
                    }
                    .into())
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
    } else {
        "点击练习按钮"
    };
    let intent = clock.record(Event::Typed(text.into())).unwrap();
    memory.record(intent, flow_core::session::Source::Typed, text);
    let app = Arc::new(shell::App {
        inner: Mutex::new(shell::Inner {
            clock,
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
    });
    let (tx, rx) = watch::channel(None);
    let fixture = async {
        let mut revision = 1;
        loop {
            sleep(Duration::from_millis(12)).await;
            let mut i = app.lock();
            if let Some(r) = i.review.take() {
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
                jpeg: vec![SENT.get() as u8],
                dims: (32, 32),
                rgb: vec![0; 3072],
            }));
        }
    };
    let handled = tokio::select! {
    _=fixture=>unreachable!(),
    handled=driver::handle(&app,&conn,&rx,intent,native_input::serial())=>handled
    };
    assert_eq!(handled, case != Case::ReadOnly);
    let calls = conn.calls.lock().unwrap();
    use Service::*;
    match case {
        Case::Pass | Case::FollowUp => {
            assert_eq!(*calls, [Planner, Owl, Owl, Planner, Planner]);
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
        Case::Unverified => assert_eq!(*calls, [Planner, Owl, Owl, Planner]),
        Case::ReadOnly | Case::NoHotkey => assert!(calls.is_empty()),
        Case::Disagree => assert_eq!(*calls, [Planner, Owl, Owl]),
        _ => assert_eq!(*calls, [Planner, Owl]),
    }
    assert_eq!(
        SENT.get(),
        usize::from(matches!(
            case,
            Case::Pass | Case::FollowUp | Case::Unverified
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

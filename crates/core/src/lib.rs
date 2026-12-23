//! Only the native process owns the clock and can issue a local consent event.
pub mod audio;
pub mod guard;
pub mod wire;
use serde::Serialize;
use std::{collections::VecDeque, time::Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Mode {
    Waiting,
    Flow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Scope {
    Monitor(isize),
    Window { hwnd: isize, pid: u32 },
}
impl Default for Scope {
    fn default() -> Self {
        Self::Monitor(0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub session: u64,
    pub epoch: u64,
    pub turn: u64,
    pub utterance: u64,
    pub ms: u64,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Frame(u64),
    VoiceStart,
    Audio,
    Transcript(String),
    Typed(String),
    Takeover,
    VoiceEnd,
}
#[derive(Debug)]
pub struct Timeline {
    origin: Instant,
    pub mode: Mode,
    pub scope: Scope,
    pub mic: bool,
    pub replies: bool,
    session: u64,
    epoch: u64,
    turn: u64,
    utterance: u64,
    speaking: bool,
    held: bool,
    skip_review: bool,
    task: Option<Stamp>,
    events: VecDeque<(Stamp, Event)>,
    last_action: u64,
    steps: u8,
}
impl Default for Timeline {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
            mode: Mode::Waiting,
            scope: Scope::default(),
            mic: false,
            replies: true,
            session: 0,
            epoch: 0,
            turn: 0,
            utterance: 0,
            speaking: false,
            held: true,
            skip_review: false,
            task: None,
            events: VecDeque::new(),
            last_action: 0,
            steps: 0,
        }
    }
}
impl Timeline {
    pub fn stamp(&self) -> Stamp {
        Stamp {
            session: self.session,
            epoch: self.epoch,
            turn: self.turn,
            utterance: self.utterance,
            ms: self.origin.elapsed().as_millis() as u64,
        }
    }
    pub fn start(&mut self, hotkey: bool, excluded: bool) -> bool {
        if !hotkey || !excluded || self.mode != Mode::Waiting {
            return false;
        }
        self.session += 1;
        self.mode = Mode::Flow;
        self.invalidate();
        true
    }
    pub fn stop(&mut self) {
        self.mode = Mode::Waiting;
        self.skip_review = false;
        self.session += 1;
        self.mic = false;
        self.speaking = false;
        self.invalidate();
        self.events.clear()
    }
    /// Local UI only. A policy change revokes outstanding proposals even in the same Flow.
    pub fn set_skip_review(&mut self, enabled: bool) -> bool {
        if enabled && self.mode != Mode::Flow {
            return false;
        }
        self.invalidate();
        self.skip_review = enabled;
        true
    }
    pub fn skip_review(&self) -> bool {
        self.mode == Mode::Flow && self.skip_review
    }
    pub fn select(&mut self, scope: Scope) {
        self.scope = scope;
        self.session += 1;
        // The old window's review waiver must not transfer to another source.
        // If audio continues, keep the freeze until its matching voice end.
        self.skip_review = false;
        self.invalidate();
        self.events.clear()
    }
    pub fn microphone(&mut self, on: bool) {
        self.mic = on;
        self.utterance += 1;
        self.speaking = false;
        self.invalidate()
    }
    pub fn reply_enabled(&self) -> bool {
        self.mode == Mode::Flow && self.replies && self.mic
    }
    pub fn invalidate(&mut self) {
        self.epoch += 1;
        self.task = None;
        self.held = true;
        self.steps = 0;
    }
    pub fn active(&self, s: Stamp) -> bool {
        self.mode == Mode::Flow && s.session == self.session
    }
    pub fn current(&self, s: Stamp) -> bool {
        self.active(s) && s.epoch == self.epoch
    }
    // A mouse move revokes input permission without destroying a read-only answer or ASR segment.
    pub fn same_turn(&self, s: Stamp) -> bool {
        self.active(s) && self.turn == s.turn
    }
    pub fn same_utterance(&self, s: Stamp) -> bool {
        self.active(s) && self.mic && self.utterance == s.utterance
    }
    pub fn question(&self, stamp: Stamp) -> Option<String> {
        if !self.same_turn(stamp) {
            return None;
        }
        let mut text = None;
        let mut speech = None;
        for (s, e) in self.inputs() {
            if s.ms.abs_diff(stamp.ms) > 2500 {
                continue;
            }
            match e {
                Event::Transcript(t) if s.utterance == stamp.utterance => {
                    speech = Some(format!("语音：{t}"))
                }
                Event::Typed(t) => text = Some(format!("文字：{t}")),
                _ => {}
            }
        }
        let result = [speech, text]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n");
        (!result.is_empty()).then_some(result)
    }
    pub fn record(&mut self, item: Event) -> Option<Stamp> {
        if self.mode != Mode::Flow {
            return None;
        }
        match &item {
            Event::Audio | Event::VoiceStart | Event::VoiceEnd | Event::Transcript(_)
                if !self.mic =>
            {
                return None;
            }
            Event::Takeover => self.invalidate(),
            Event::VoiceStart => {
                self.utterance += 1;
                self.turn += 1;
                self.invalidate();
                self.speaking = true
            }
            Event::VoiceEnd => self.speaking = false,
            Event::Typed(t) | Event::Transcript(t) => {
                if t.trim().is_empty() || t.len() > 4096 || t.chars().any(char::is_control) {
                    return None;
                }
                self.turn += 1;
                self.invalidate();
            }
            _ => {}
        }
        let stamp = self.stamp();
        // Keep control events even on fast monitors. Media bytes live only in bounded channels.
        if matches!(item, Event::Frame(_) | Event::Audio | Event::Takeover) {
            self.events
                .retain(|(_, e)| std::mem::discriminant(e) != std::mem::discriminant(&item));
        }
        if self.events.len() >= 32 {
            self.events.pop_front();
        }
        let frozen = self.speaking && matches!(item, Event::Typed(_) | Event::Transcript(_));
        self.events.push_back((stamp, item));
        if frozen {
            // Mixed input is still available as dialogue, but the end of a
            // speech segment cannot arm a command issued during the freeze.
            self.invalidate();
        }
        Some(stamp)
    }
    pub fn inputs(&self) -> impl Iterator<Item = &(Stamp, Event)> {
        let now = self.stamp();
        self.events
            .iter()
            .filter(move |(s, _)| s.session == now.session && now.ms.saturating_sub(s.ms) <= 20_000)
    }
    // Native-only, after explicit task intent is resolved. Dialogues and observations never call this.
    pub fn authorize(&mut self, intent: Stamp) -> bool {
        if self.speaking
            || self.task.is_some()
            || !self.current(intent)
            || self.stamp().ms.saturating_sub(intent.ms) > automation::MAX_MS
            || !self
                .events
                .iter()
                .any(|(s, e)| *s == intent && matches!(e, Event::Typed(_) | Event::Transcript(_)))
        {
            return false;
        }
        self.task = Some(intent);
        self.held = false;
        true
    }
    pub(crate) fn consume(&mut self, id: u64) -> bool {
        if id <= self.last_action || self.steps >= automation::MAX_STEPS {
            return false;
        }
        self.last_action = id;
        self.steps += 1;
        true
    }
    pub fn armed(&self, stamp: Stamp) -> bool {
        self.current(stamp)
            && !self.speaking
            && !self.held
            && self
                .task
                .is_some_and(|s| self.stamp().ms.saturating_sub(s.ms) < automation::MAX_MS)
    }
    pub fn literal(&self, text: &str) -> bool {
        self.events.iter().any(|(s, e)| {
            Some(*s) == self.task
                && matches!(e,Event::Typed(v)|Event::Transcript(v) if automation::literal(v,text))
        })
    }
}

pub mod automation;
pub mod echo;
pub mod grounding;
pub mod lifecycle;

pub mod live;
pub mod local;
pub mod session;

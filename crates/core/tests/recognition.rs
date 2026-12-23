use flow_core::{
    Event, Scope, Timeline,
    audio::{Edge, Vad},
    live::Voice,
    session::{SessionManager, Source},
};

#[test]
fn recognition_only_has_no_outbound_audio_or_playback() {
    let mut v = Voice::default();
    let mut rx = v.microphone(true).unwrap();
    v.responding = true;
    v.play.lock().unwrap().push_back(0.5);
    v.metrics.connected = true;
    v.microphone(false);
    let generation = v.generation;
    v.recognition_only(true);
    assert!(v.generation > generation && v.mic && v.muted);
    assert!(!v.responding && !v.metrics.connected);
    assert!(!v.queue(vec![0; 16000], 1, false));
    assert!(rx.is_closed() && rx.try_recv().is_err());
    assert!(v.play.lock().unwrap().is_empty());
    assert_eq!(v.diagnostics().audio_queued, 0);
    v.speaking = true;
    v.pending_asr = 1;
    v.recognition_only(false);
    assert!(!v.mic && !v.speaking && v.pending_asr == 0);
}
#[test]
fn transcript_is_not_a_typed_command_and_stays_redacted() {
    let mut m = SessionManager::default();
    let mut t = Timeline::default();
    assert!(t.start(true, true));
    t.microphone(true);
    let a = t.record(Event::VoiceStart).unwrap();
    m.start_recognition(a, Source::WindowsSpeech);
    t.record(Event::VoiceEnd);
    m.transcript(a, "点击蓝色按钮");
    assert_eq!(m.last_transcript(), "点击蓝色按钮");
    assert_eq!(m.recent().last().unwrap().source, Source::WindowsSpeech);
    assert!(!t.authorize(a));
    let b = t.record(Event::Typed("新建标签页".into())).unwrap();
    m.record(b, Source::Typed, "新建标签页");
    assert_eq!(m.last_transcript(), "点击蓝色按钮");
    let c = t.record(Event::VoiceStart).unwrap();
    m.start_recognition(c, Source::WindowsSpeech);
    m.transcript(c, "请填写密码");
    assert_eq!(m.last_transcript(), "〔敏感内容省略〕");
    assert!(!t.same_turn(a) && !t.same_utterance(a));
    m.reset();
    m.transcript(c, "迟到的转写");
    assert_eq!(m.last_transcript(), "");
    assert_eq!(m.count(), 0);
}
#[test]
fn passive_preview_never_reseeds_or_rolls_into_model_context() {
    let mut m = SessionManager::default();
    let mut t = Timeline::default();
    assert!(t.start(true, true));
    t.microphone(true);
    for _ in 0..16 {
        let stamp = t.record(Event::VoiceStart).unwrap();
        m.start_recognition(stamp, Source::Paraformer);
        t.record(Event::VoiceEnd);
        m.preview_transcript(stamp, "仅供本机查看的短句");
        assert_eq!(m.last_transcript(), "仅供本机查看的短句");
    }
    assert!(!m.query("描述画面").contains("仅供本机查看"));
    assert!(!m.snapshot().contains("仅供本机查看"));
    assert!(!m.summary.text().contains("仅供本机查看"));
    assert_eq!(m.count(), 0);
    let stamp = t.record(Event::VoiceStart).unwrap();
    m.start_recognition(stamp, Source::Paraformer);
    t.record(Event::VoiceEnd);
    m.preview_transcript(stamp, "这是密码");
    assert_eq!(m.last_transcript(), "〔敏感内容省略〕");
    let intent = t.record(Event::Transcript("新建标签页".into())).unwrap();
    m.record(intent, Source::Paraformer, "新建标签页");
    assert_eq!(m.last_transcript(), "新建标签页");
    assert!(m.query("描述画面").contains("新建标签页"));
}

#[test]
fn long_speech_never_splits_into_two_commands() {
    let mut v = Vad::default();
    let hot = [900; 320];
    let idle = [0; 320];
    assert!(matches!(v.feed(&hot), Edge::None));
    assert!(matches!(v.feed(&hot), Edge::Start));
    for _ in 0..1500 {
        assert!(matches!(v.feed(&hot), Edge::None));
    }
    for _ in 0..19 {
        assert!(matches!(v.feed(&idle), Edge::None));
    }
    assert!(matches!(v.feed(&idle), Edge::Discarded));
    assert!(matches!(v.feed(&hot), Edge::None));
    assert!(matches!(v.feed(&hot), Edge::Start));
    for _ in 0..19 {
        assert!(matches!(v.feed(&idle), Edge::None));
    }
    assert!(matches!(v.feed(&idle),Edge::End(buf) if buf.len()==22*320));
}

#[test]
fn changing_windows_revokes_consent_and_preserves_voice_freeze() {
    let mut t = Timeline::default();
    t.select(Scope::Window { hwnd: 1, pid: 10 });
    assert!(t.start(true, true));
    t.microphone(true);
    assert!(t.set_skip_review(true));
    let speaking = t.record(Event::VoiceStart).unwrap();
    t.select(Scope::Window { hwnd: 2, pid: 11 });
    assert!(!t.skip_review());
    assert!(!t.current(speaking) && !t.same_utterance(speaking));
    let typed = t.record(Event::Typed("新建标签页".into())).unwrap();
    assert!(!t.authorize(typed));
    t.record(Event::VoiceEnd);
    assert!(!t.authorize(typed));
    let next = t.record(Event::Typed("新建标签页".into())).unwrap();
    assert!(t.authorize(next));
}

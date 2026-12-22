use base64::{Engine, engine::general_purpose::STANDARD};
use flow_core::{audio::*, guard::*, wire::*, *};
fn flow() -> Timeline {
    let mut t = Timeline::default();
    assert!(t.start(true, true));
    t
}
fn surface(scope: Scope) -> Surface {
    Surface {
        scope,
        left: -3840,
        top: -140,
        width: 3840,
        height: 2160,
        dpi: 144,
        foreground: 71,
        pid: 403,
        process_start: 7000,
        roi: 1,
    }
}
fn prepared(scope: Scope) -> (Timeline, Proposal) {
    let mut t = flow();
    t.select(scope);
    let stamp = t.record(Event::Typed("请填写 张三".into())).unwrap();
    assert!(t.authorize(stamp));
    let p = Proposal {
        id: 1,
        stamp: t.record(Event::Frame(1)).unwrap(),
        surface: surface(scope),
        risk: Risk::Ordinary,
        point: (500, 500),
        text: Some("张三".into()),
    };
    (t, p)
}
#[test]
fn primary_by_default_no_early_media() {
    let mut t = Timeline::default();
    assert_eq!(t.mode, Mode::Waiting);
    assert_eq!(t.scope, Scope::Monitor(0));
    assert!(t.record(Event::Frame(1)).is_none());
    assert!(!t.reply_enabled());
    assert!(!t.start(false, true));
    assert!(!t.start(true, false));
    assert!(t.start(true, true));
    assert!(!t.start(true, true));
}
#[test]
fn video_cannot_arm() {
    let mut t = flow();
    for n in 1..100 {
        let f = t.record(Event::Frame(n)).unwrap();
        assert!(!t.authorize(f));
        assert!(!t.armed(f))
    }
    assert_eq!(t.inputs().count(), 1)
}
#[test]
fn concurrent_media_share_clock() {
    let mut t = flow();
    t.microphone(true);
    for e in [
        Event::Frame(9),
        Event::Audio,
        Event::VoiceStart,
        Event::Typed("第二个".into()),
        Event::VoiceEnd,
        Event::Transcript("在哪里".into()),
    ] {
        t.record(e).unwrap();
    }
    let ev = t.inputs().collect::<Vec<_>>();
    assert_eq!(ev.len(), 6);
    assert!(
        ev.windows(2)
            .all(|p| p[0].0.session == p[1].0.session && p[0].0.ms <= p[1].0.ms)
    );
}
#[test]
fn speaker_mute_never_stops_transcription() {
    let mut t = flow();
    t.microphone(true);
    assert!(t.reply_enabled());
    t.replies = false;
    assert!(!t.reply_enabled());
    assert!(t.record(Event::Transcript("打开".into())).is_some());
    t.microphone(false);
    assert!(t.record(Event::Transcript("打开".into())).is_none());
    assert!(t.record(Event::Typed("打开".into())).is_some())
}
#[test]
fn f8_clears_session_ignores_late_results() {
    let (mut t, p) = prepared(Scope::default());
    t.stop();
    assert_eq!(t.mode, Mode::Waiting);
    assert_eq!(t.inputs().count(), 0);
    assert!(!t.mic);
    t.start(true, true);
    assert!(!t.active(p.stamp));
    assert_eq!(validate(&mut t, &p, p.surface, true, None), None)
}
#[test]
fn physical_takeover_keeps_video_only() {
    let (mut t, p) = prepared(Scope::default());
    t.record(Event::Takeover);
    assert!(t.active(p.stamp));
    assert!(!t.armed(p.stamp));
    assert!(t.record(Event::Frame(2)).is_some());
    assert!(!t.authorize(p.stamp))
}
#[test]
fn speaking_blocks_even_before_transcript() {
    let mut t = flow();
    t.microphone(true);
    let task = t.record(Event::Typed("继续".into())).unwrap();
    assert!(t.authorize(task));
    t.record(Event::VoiceStart);
    assert!(!t.armed(task));
    let second = t.record(Event::Typed("继续".into())).unwrap();
    assert!(!t.authorize(second));
    t.record(Event::VoiceEnd);
    assert!(!t.armed(task))
}
#[test]
fn changing_scope_never_replays() {
    let (mut t, p) = prepared(Scope::default());
    t.select(Scope::Window { hwnd: 71, pid: 403 });
    assert_eq!(t.mode, Mode::Flow);
    assert!(!t.active(p.stamp));
    assert_eq!(t.inputs().count(), 0)
}
#[test]
fn normalized_negative_and_scaled() {
    let s = surface(Scope::Monitor(9));
    assert_eq!(s.map(0, 0), Some((-3840, -140)));
    assert_eq!(s.map(500, 500), Some((-1920, 940)));
    assert!(s.map(1000, 0).is_none());
    assert!(s.map(10, 1000).is_none())
}
#[test]
fn no_wrong_pid_focus_roi_dpi_or_occlusion() {
    for scope in [Scope::Monitor(0), Scope::Window { hwnd: 71, pid: 403 }] {
        let (mut t, p) = prepared(scope);
        let s = p.surface;
        for changed in [
            Surface { left: 88, ..s },
            Surface { dpi: 192, ..s },
            Surface {
                foreground: 10,
                ..s
            },
            Surface { pid: 12, ..s },
            Surface {
                process_start: 1,
                ..s
            },
            Surface { roi: 2, ..s },
        ] {
            assert!(validate(&mut t, &p, changed, true, None).is_none());
        }
        assert!(validate(&mut t, &p, s, false, None).is_none());
        assert!(validate(&mut t, &p, s, true, None).is_some());
        assert!(validate(&mut t, &p, s, true, None).is_none());
    }
}
#[test]
fn bound_consent_and_no_replay() {
    for risk in [
        Risk::Delete,
        Risk::Send,
        Risk::Login,
        Risk::Pay,
        Risk::Install,
        Risk::Terminal,
        Risk::Unknown,
    ] {
        let (mut t, mut p) = prepared(Scope::default());
        p.risk = risk;
        assert!(validate(&mut t, &p, p.surface, true, None).is_none());
        let expired = Consent::from_local_confirmation(&p);
        p.point.0 += 1;
        assert!(validate(&mut t, &p, p.surface, true, Some(expired)).is_none());
        let approve = || Some(Consent::from_local_confirmation(&p));
        assert!(validate(&mut t, &p, p.surface, true, approve()).is_some());
        assert!(validate(&mut t, &p, p.surface, true, approve()).is_none());
    }
}
#[test]
fn exact_literal_only() {
    let (mut t, mut p) = prepared(Scope::default());
    for other in ["张四", " 张三。", "\u{200b}", "\n", ""] {
        p.text = Some(other.into());
        assert!(validate(&mut t, &p, p.surface, true, None).is_none())
    }
}
#[test]
fn hard_step_budget() {
    let (mut t, mut p) = prepared(Scope::default());
    for id in 1..=11 {
        p.id = id;
        assert_eq!(
            validate(&mut t, &p, p.surface, true, None).is_some(),
            id <= 10
        )
    }
}
#[test]
fn voice_edge_and_preroll() {
    let mut v = Vad::default();
    for _ in 0..20 {
        assert!(matches!(v.feed(&[0; 320]), Edge::None))
    }
    v.feed(&[400; 320]);
    assert!(matches!(v.feed(&[400; 320]), Edge::Start));
    for _ in 0..19 {
        v.feed(&[0; 320]);
    }
    assert!(matches!(v.feed(&[0;320]),Edge::End(b) if b.len()==10240));
}
#[test]
fn ima_matches_audioop_and_caps() {
    let mut samples = [0; 320];
    samples[..8].copy_from_slice(&[0, 22, -563, 642, 12, -321, 801, -1299]);
    let b = ima(&samples).unwrap();
    assert_eq!(&b[..4], &[7, 247, 159, 127]);
    assert_eq!(b.len(), 160);
    assert_eq!(ima(&samples).unwrap(), b);
    assert!(ima(&[]).is_none());
    assert!(ima(&[0; 319]).is_none());
    assert!(ima(&vec![0; 320320]).is_none())
}
#[test]
fn one_audio_packet_one_optional_jpeg() {
    assert_eq!(init()["payload"]["mode"], "full_duplex");
    assert!(append(&[], Some(&[255, 216])).is_none());
    let mono = vec![16384; 16000];
    assert!(
        append(&mono, None).unwrap()["input"]
            .get("video_frames")
            .is_none()
    );
    let x = append(&mono, Some(&[255, 216, 255, 217])).unwrap();
    let b = STANDARD
        .decode(x["input"]["audio_base64"].as_str().unwrap())
        .unwrap();
    assert_eq!(b.len(), 64000);
    assert_eq!(&b[..4], &0.5f32.to_le_bytes());
    assert_eq!(x["input"]["video_frames"].as_array().unwrap().len(), 1);
    assert_eq!(x["input"]["max_slice_nums"], 1);
    assert!(x["input"].get("messages").is_none());
    assert!(append(&mono, Some(&[1, 2])).is_none())
}
#[test]
fn fixed_service_mapping() {
    assert_eq!(
        SERVICES.map(Service::ports),
        [
            (18080, 8080),
            (18722, 18722),
            (18723, 18723),
            (18724, 18724)
        ]
    )
}

#[test]
fn mixed_turn_survives_input_without_granting_control() {
    let mut t = flow();
    t.microphone(true);
    let speech = t.record(Event::VoiceStart).unwrap();
    let typed = t.record(Event::Typed("第一行".into())).unwrap();
    t.record(Event::VoiceEnd);
    assert!(t.same_utterance(speech));
    let input = t.record(Event::Transcript("是什么".into())).unwrap();
    for _ in 0..128 {
        t.record(Event::Takeover);
    }
    assert!(!t.current(input));
    assert!(t.same_turn(input));
    assert!(!t.same_turn(typed));
    let q = t.question(input).unwrap();
    assert!(q.contains("第一行") && q.contains("是什么"));
    assert!(!t.authorize(input));
    assert!(!t.armed(input));
    t.record(Event::VoiceStart);
    assert!(!t.same_utterance(speech));
    assert!(t.question(input).is_none())
}
#[test]
fn pending_asr_cannot_cross_microphone_or_scope_changes() {
    let mut t = flow();
    t.microphone(true);
    let old = t.record(Event::VoiceStart).unwrap();
    t.microphone(false);
    t.microphone(true);
    assert!(!t.same_utterance(old));
    let other = t.record(Event::VoiceStart).unwrap();
    t.select(Scope::Monitor(7));
    assert!(!t.same_utterance(other))
}
#[test]
fn wrong_foreground_in_window_is_blocked_even_on_unchanged_frame() {
    let (mut t, p) = prepared(Scope::Window { hwnd: 99, pid: 403 });
    assert!(validate(&mut t, &p, p.surface, true, None).is_none());
}

#[test]
fn temporary_review_setting_is_local_and_expires_on_stop() {
    let mut clock = Timeline::default();
    assert!(!clock.set_skip_review(true));
    assert!(clock.start(true, true));
    assert!(!clock.skip_review());
    assert!(clock.set_skip_review(true));
    assert!(!clock.armed(clock.stamp()));
    assert!(clock.skip_review());
    clock.stop();
    assert!(!clock.skip_review());
    assert!(clock.start(true, true));
    assert!(!clock.skip_review());
}
#[test]
fn changing_review_policy_never_revives_pending_actions() {
    let (mut clock, mut p) = prepared(Scope::default());
    p.risk = Risk::Send;
    assert!(clock.set_skip_review(true));
    assert!(validate(&mut clock, &p, p.surface, true, None).is_none());
    let s = clock.record(Event::Typed("填写 张三".into())).unwrap();
    assert!(clock.authorize(s));
    p.stamp = s;
    let mut forged = p.clone();
    forged.text = Some("李四".into());
    assert!(validate(&mut clock, &forged, p.surface, true, None).is_none());
    assert!(validate(&mut clock, &p, p.surface, true, None).is_some());
    assert!(validate(&mut clock, &p, p.surface, true, None).is_none());
    p.id += 1;
    assert!(clock.set_skip_review(false));
    assert!(validate(&mut clock, &p, p.surface, true, None).is_none());
}

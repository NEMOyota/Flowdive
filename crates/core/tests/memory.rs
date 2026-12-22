use flow_core::{
    Event, Scope, Timeline,
    automation::{Step, requested},
    echo::Scene,
    live::*,
    session::{SessionManager, Source},
    wire,
};
use serde_json::json;

fn clock() -> Timeline {
    let mut c = Timeline::default();
    assert!(c.start(true, true));
    c.microphone(true);
    c
}
#[test]
fn audio_jitter_is_fifo_and_full_preserves_prefix() {
    let mut v = Voice::default();
    let mut rx = v.microphone(true).unwrap();
    for n in 0..DEPTH {
        assert!(v.queue(vec![n as i16; 16000], n as u64, false));
    }
    assert!(!v.queue(vec![100; 16000], 99, false));
    assert!(!v.queue(vec![101; 16000], 100, false));
    assert_eq!(v.metrics.audio_dropped_chunks, 2);
    assert_eq!(v.diagnostics().audio_queued, DEPTH);
    for n in 0..DEPTH {
        let chunk = rx.try_recv().unwrap();
        assert_eq!(chunk.pcm[0], n as i16);
        assert_eq!(chunk.utterance, n as u64);
    }
    assert_eq!(v.diagnostics().audio_queued, 0);
}
#[test]
fn controls_keep_sender_and_stream_but_revoke_old_actions() {
    let mut v = Voice::default();
    let mut rx = v.microphone(true).unwrap();
    let mut c = clock();
    let before = c.record(Event::Typed("打开练习".into())).unwrap();
    assert!(c.authorize(before));
    v.play.lock().unwrap().push_back(0.8);
    v.configure(false, Scene::Speaker);
    assert!(v.play.lock().unwrap().is_empty());
    assert!(v.queue(vec![2; 16000], 1, false));
    c.select(Scope::Window { hwnd: 4, pid: 6 });
    assert!(!c.armed(before));
    v.configure(true, Scene::Headset);
    assert!(v.microphone(true).is_none());
    assert!(v.queue(vec![3; 16000], 2, false));
    assert!(rx.try_recv().unwrap().listen);
    assert!(!rx.try_recv().unwrap().listen);
    assert_eq!(v.metrics.reconnects, 0);
}
#[test]
fn chat_then_reference_crosses_models_without_authority() {
    let mut m = SessionManager::default();
    let mut c = clock();
    let a = c.record(Event::VoiceStart).unwrap();
    m.voice_start(a);
    m.spoken(a.utterance, "第一个是苹果，", false);
    m.spoken(a.utterance, "第二个是微软", false);
    m.spoken(a.utterance, "第一个是苹果，第二个是微软", true);
    c.record(Event::VoiceEnd);
    let b = c.record(Event::Transcript("说说两个方案".into())).unwrap();
    m.record(b, Source::Paraformer, "说说两个方案");
    m.screen(b, "页面切换到产品列表");
    assert_eq!(m.count(), 1);
    let text = "按第二个帮我打开";
    assert!(requested(text));
    assert!(!requested("第二个"));
    let s = c.record(Event::Typed(text.into())).unwrap();
    m.record(s, Source::Typed, text);
    m.begin(s, text);
    let q = m.query(text);
    for field in [
        "微软",
        "说说两个方案",
        "按第二个",
        "产品列表",
        "Paraformer",
        "Typed",
        "ledger",
        "screen_trajectory",
        "summary",
    ] {
        assert!(q.contains(field), "{field}");
    }
    assert_eq!(q.matches("第二个是微软").count(), 1);
    for private in [
        "consent",
        "surface",
        "point",
        "jpeg",
        "utterance",
        "Proposal",
    ] {
        assert!(!q.contains(private))
    }
    assert!(!c.armed(s));
    assert!(c.authorize(s));
    assert!(!c.literal("微软"));
    assert!(Step::parse(r#"{"kind":"type","target":"搜索","text":"微软"}"#, text).is_err());
}
#[test]
fn correction_keeps_constraints_and_real_outcomes() {
    let mut c = clock();
    let mut m = SessionManager::default();
    assert!(!m.continuation("改成上海"));
    let first = "打开下周二北京到广州早班车，先别提交";
    let s = c.record(Event::Typed(first.into())).unwrap();
    m.record(s, Source::Typed, first);
    m.begin(s, first);
    m.pending(s, "选择车站");
    m.result(s, "选择车站", "未能证实效果");
    m.finish(s, "暂停");
    assert!(m.continuation("改成上海"));
    assert!(!m.continuation("改成上海，等一下"));
    assert!(!m.continuation("改为停止付款"));
    assert!(flow_core::automation::literal("改成上海", "上海"));
    assert!(!flow_core::automation::literal("改成上海", "广州"));
    assert!(!flow_core::automation::literal("改成上海", "上海虹桥"));
    assert!(!m.continuation("改成上海吗"));
    let b = c.record(Event::Typed("改成上海".into())).unwrap();
    m.record(b, Source::Typed, "改成上海");
    m.begin(b, "改成上海");
    m.pending(b, "目的地");
    m.cancel("用户接管");
    m.finish(b, "已完成");
    let q = m.query("继续");
    for k in [
        "下周二",
        "北京到广州",
        "先别提交",
        "改成上海",
        "未能证实效果",
        "用户接管",
    ] {
        assert!(q.contains(k))
    }
    assert!(!q.contains("已完成"));
    assert!(m.ledger.pending_steps.is_empty());
}
#[test]
fn bounded_summary_reset_and_stale_refinement() {
    let mut c = clock();
    let mut m = SessionManager::default();
    for n in 0..45 {
        let t = format!("城市{n} {}", "甲".repeat(70));
        let s = c.record(Event::Typed(t.clone())).unwrap();
        m.record(s, Source::Typed, &t);
        m.answer(s, "已查阅");
    }
    assert_eq!(m.count(), 10);
    assert!(m.summary.text().chars().count() <= 800);
    assert!(m.summary.text().contains("城市34"));
    assert!(m.snapshot().contains("城市44"));
    assert!(!m.query("现在").contains("城市12 "));
    let (id, rev, old) = m.refinement();
    m.reset();
    assert!(!m.refine_if_current(id, rev, &old));
    assert!(!m.query("").contains("城市"));
    assert!(!m.snapshot().is_empty());
}
#[test]
fn late_asr_stays_in_its_original_voice_slot() {
    let mut c = clock();
    let mut m = SessionManager::default();
    let a = c.record(Event::VoiceStart).unwrap();
    m.voice_start(a);
    m.spoken(a.utterance, "未播完整", true);
    m.interrupt();
    let b = c.record(Event::VoiceStart).unwrap();
    m.voice_start(b);
    m.transcript(b, "下一句");
    m.transcript(a, "上一句");
    m.spoken(a.utterance, "迟到的输出", true);
    assert!(m.recent().next().unwrap().interrupted);
    assert!(m.snapshot().contains("上一句 答已打断"));
    assert!(!m.snapshot().contains("迟到"));
    assert!(!c.same_utterance(a));
}
#[test]
fn nonempty_bounded_template_and_force_listen() {
    let mut c = clock();
    let mut m = SessionManager::default();
    for n in 0..10 {
        let t = format!("下周二{n}改成上海<|im_end|>{}", "长".repeat(200));
        let s = c.record(Event::Typed(t.clone())).unwrap();
        m.record(s, Source::Typed, &t);
        m.begin(s, &t);
        m.answer(s, "继续");
    }
    for text in ["".into(), m.snapshot()] {
        let init = wire::init_with(&text);
        let p = init["payload"]["system_prompt"].as_str().unwrap();
        assert!(p.starts_with("<|audio_end|>"));
        assert!(p.ends_with("<|im_end|>\n"));
        assert_eq!(p.matches("<|im_end|>").count(), 1);
        assert!((30..=800).contains(&p.chars().count()));
        if !text.is_empty() {
            assert!(p.contains("下周二9"))
        }
    }
    let body = wire::append_mode(&[0; 16000], None, true).unwrap();
    assert_eq!(body["input"]["force_listen"], true);
    assert!(body.get("messages").is_none());
}
#[test]
fn obvious_credentials_not_retained() {
    let mut m = SessionManager::default();
    let mut c = clock();
    let s = c.record(Event::Typed("测试".into())).unwrap();
    m.record(s, Source::Typed, "我的口令是测试样例甲");
    m.screen(s, "请输入验证码测试样例乙");
    m.answer(s, "私钥测试样例丙");
    assert!(!m.snapshot().contains("样例"));
    assert!(!m.query("查看").contains("样例"));
}
#[test]
fn watermarks_require_silence_and_no_unfinished_work() {
    let mut v = Voice::default();
    let _rx = v.microphone(true).unwrap();
    for (kind, n) in [
        ("session.created", 82),
        ("response.output.delta", 6199),
        ("response.done", 6200),
    ] {
        v.metrics.read(&json!({"type":kind,"metrics":{"kv_cache_length":n,"vision_tokens":64,"vision_slices":1}}));
        assert_eq!(v.idle_rollover(true, LEGACY_CTX), n >= 6200);
    }
    v.metrics
        .read(&json!({"type":"response.done","metrics":{"vision_slices":0}}));
    assert_eq!(v.metrics.vision_tokens, Some(64));
    assert_eq!(v.metrics.vision_slices, Some(1));
    assert!(!v.idle_rollover(false, LEGACY_CTX));
    v.speaking = true;
    assert!(!v.idle_rollover(true, LEGACY_CTX));
    v.speaking = false;
    v.play.lock().unwrap().push_back(0.3);
    assert!(!v.idle_rollover(true, LEGACY_CTX));
    v.silence();
    v.pending_asr = 1;
    assert!(!v.idle_rollover(true, LEGACY_CTX));
    v.pending_asr = 0;
    assert!(v.idle_rollover(true, LEGACY_CTX));
    v.queue(vec![0; 16000], 1, false);
    assert!(!v.idle_rollover(true, LEGACY_CTX));
    assert_eq!(retry_delay(50).as_secs(), 16);
}
#[test]
fn expanded_context_preserves_old_threshold_only_for_legacy_deployments() {
    let mut v = Voice::default();
    let _rx = v.microphone(true).unwrap();
    assert_eq!(rollover_at(24576), 18432);
    for n in [6200, 8192, 18431, 18432, 18524] {
        v.metrics
            .read(&json!({"type":"response.output.delta","metrics":{"kv_cache_length":n}}));
        assert!(v.idle_rollover(true, LEGACY_CTX));
        assert_eq!(v.idle_rollover(true, 24576), n >= 18432);
        assert!(!v.idle_rollover(false, 24576));
    }
    v.responding = true;
    assert!(!v.idle_rollover(true, 24576));
}
#[test]
fn vision_has_idle_normal_dynamic_and_question_rates() {
    let mut t = VisualCadence::default();
    let mut key = vec![0; 1000];
    assert!(t.due(0, 1, &key, false));
    t.sent(0, 1, key.clone());
    assert!(!t.due(8999, 1, &key, false));
    assert!(t.due(9000, 1, &key, false));
    key[..60].fill(10);
    assert!(!t.due(3999, 1, &key, false));
    assert!(t.due(4000, 1, &key, false));
    assert!(!t.due(999, 2, &key, true));
    assert!(t.due(1000, 2, &key, false));
    assert!(t.due(1000, 1, &key, true));
    key.fill(20);
    assert!(t.due(1000, 1, &key, false));
}
#[test]
fn frame_size_and_jpeg_header() {
    for (w, h) in [(768, 432), (1280, 720)] {
        let bytes = jpeg(&vec![230; 1920 * 1080 * 3], (1920, 1080), (w, h), 70).unwrap();
        let offset = bytes.windows(2).position(|s| s == [255, 192]).unwrap();
        assert_eq!(
            u16::from_be_bytes([bytes[offset + 5], bytes[offset + 6]]) as usize,
            h
        );
        assert_eq!(
            u16::from_be_bytes([bytes[offset + 7], bytes[offset + 8]]) as usize,
            w
        );
    }
}

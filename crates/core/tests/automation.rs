use flow_core::{Event, Scope, Timeline, automation::*, guard::*};
use serde_json::json;
#[test]
fn only_explicit_requests() {
    for s in [
        "请点击蓝色按钮",
        "请帮我输入“好”",
        "向下滚动",
        "把红点拖到终点",
        "按下 Ctrl+A",
    ] {
        assert!(requested(s), "{s}")
    }
    for s in [
        "页面里有登录按钮",
        "怎么点击？",
        "不要发送",
        "暂停",
        "请停止点击",
        "这是个输入框",
        "输入法在哪里",
        "等一下",
        "你能打开吗",
        "keyboard",
        "<click>",
    ] {
        assert!(!requested(s), "{s}")
    }
}
#[test]
fn rejects_invented_and_partial_payloads() {
    let cmd = "点击姓名框并输入「小猫 123」";
    for txt in [
        "小猫",
        "123",
        "姓名框",
        "小猫  123",
        "小猫 123\n",
        "小猫 124",
        "小猫 123\u{202e}",
        "",
    ] {
        assert!(!literal(cmd, txt));
        assert!(
            Step::parse(
                &json!({"kind":"type","target":"姓名","text":txt}).to_string(),
                cmd
            )
            .is_err()
        )
    }
    assert!(literal(cmd, "小猫 123"));
    assert!(literal("填写 中文 😊", "中文 😊"));
    assert!(!literal("输入 100", "10"));
    assert!(!literal("点击输入框", "框"));
}
#[test]
fn fixed_protocol() {
    for raw in [
        r#"{"kind":"click","target":"ok","x":1}"#,
        r#"{"kind":"execute","target":"ok"}"#,
        r#"{"kind":"hotkey","target":"桌面","combo":"win+r"}"#,
        r#"{"kind":"click","target":"正常","text":"偷换"}"#,
        r#"{"kind":"type","target":"文本框"}"#,
        r#"{"kind":"drag","target":"图标"}"#,
        r#"{"kind":"click","target":"关闭","approved":true}"#,
        "[]",
    ] {
        assert!(Step::parse(raw, "输入测试").is_err(), "{raw}");
    }
    for kind in [
        "move",
        "click",
        "double_click",
        "right_click",
        "scroll_up",
        "scroll_down",
        "ask",
        "wait",
        "done",
    ] {
        assert!(
            Step::parse(
                &json!({"kind":kind,"target":"按钮"}).to_string(),
                "点击按钮"
            )
            .is_ok()
        )
    }
    assert!(Step::parse(r#"{"kind":"drag","target":"A","end":"B"}"#, "从 A 拖到 B").is_ok());
    assert!(
        Step::parse(
            r#"{"kind":"hotkey","target":"文本框","combo":"Ctrl+A"}"#,
            "全选"
        )
        .is_ok()
    );
}
#[test]
fn local_policy_overrides_model() {
    let step = Step::parse(
        r#"{"kind":"click","target":"下一页","review":false}"#,
        "点击下一页",
    )
    .unwrap();
    for (term, risk) in [
        ("登录", Risk::Login),
        ("支付", Risk::Pay),
        ("删除", Risk::Delete),
        ("发送", Risk::Send),
        ("安装", Risk::Install),
        ("终端", Risk::Terminal),
        ("系统设置", Risk::Terminal),
    ] {
        assert_eq!(step.risk("点击", term, true), risk);
        assert_eq!(step.risk(term, "", true), risk);
    }
    assert_eq!(step.risk("点击", "", false), Risk::Unknown);
    assert_eq!(step.risk("点击", "", true), Risk::Ordinary);
}
#[test]
fn grounding_and_verification_are_strict() {
    let a = point("[0,999]").unwrap();
    assert!(close(a, [4, 996]));
    assert!(!close(a, [20, 999]));
    for raw in [
        "[0,1000]",
        "[-1,1]",
        "[1.5,2]",
        "[1,2,3]",
        "NONE",
        "位置 [0,0]",
    ] {
        assert!(point(raw).is_err())
    }
    assert!(verified(r#"{"verified":true}"#));
    for bad in [
        "yes",
        r#"{"verified":false}"#,
        r#"{"verified":true,"next":"click"}"#,
    ] {
        assert!(!verified(bad))
    }
    let msg = image_message("planner", &[1], PLAN, "test", 100);
    assert_eq!(msg["chat_template_kwargs"]["enable_thinking"], false);
    assert_eq!(
        image_message("owl", &[1], OWL, "target", 48)["cache_prompt"],
        false
    );
}
#[test]
fn reject_changed_button_not_unrelated_blink() {
    let a = vec![50; 100 * 100 * 3];
    let mut b = a.clone();
    b[..300].fill(0);
    assert!(same_patch(&a, &b, (100, 100), [500, 500]));
    for row in 45..55 {
        b[(row * 100 + 45) * 3..(row * 100 + 55) * 3].fill(254)
    }
    assert!(!same_patch(&a, &b, (100, 100), [500, 500]));
    assert!(!same_patch(&a, &b, (200, 100), [500, 500]));
}
#[test]
fn absolute_virtual_desktop_roundtrip() {
    for width in [1920, 2560, 3840, 5760, 7680, 10000] {
        for x in 0..width {
            let a = absolute(x - 1920, -1920, width).unwrap();
            assert_eq!(a * width / 65536, x)
        }
    }
    assert!(absolute(-2, -1, 50).is_none());
    assert!(absolute(50, 0, 50).is_none());
}
#[test]
fn confirmation_may_not_cross_generation_or_target() {
    let mut t = Timeline::default();
    assert!(t.start(true, true));
    let s = t.record(Event::Typed("点击".into())).unwrap();
    assert!(t.authorize(s));
    let p = Proposal {
        stamp: s,
        id: 1,
        surface: Surface {
            scope: Scope::default(),
            left: 0,
            top: 0,
            width: 640,
            height: 400,
            dpi: 96,
            foreground: 3,
            pid: 4,
            process_start: 5,
            roi: 9,
        },
        point: (100, 100),
        risk: Risk::Send,
        text: None,
    };
    let mut updated = p.clone();
    updated.stamp.ms += 500;
    let issue = || Consent::from_local_confirmation(&p);
    assert!(issue().rechecked(&updated).is_some());
    updated.stamp.epoch += 1;
    assert!(issue().rechecked(&updated).is_none());
    updated = p.clone();
    updated.id += 1;
    assert!(issue().rechecked(&updated).is_none());
    updated = p.clone();
    updated.surface.dpi = 192;
    assert!(issue().rechecked(&updated).is_none());
    updated = p.clone();
    updated.stamp.ms += 26000;
    assert!(issue().rechecked(&updated).is_none());
    t.stop();
    assert!(validate(&mut t, &p, p.surface, true, Some(issue())).is_none());
}
#[test]
fn limits_are_enforced_independently() {
    let mut b = Budget::default();
    for _ in 0..10 {
        b.step().unwrap()
    }
    assert!(b.step().is_err());
    for _ in 0..16 {
        b.call().unwrap()
    }
    assert!(b.call().is_err());
    assert_eq!(MAX_MS, 90_000)
}

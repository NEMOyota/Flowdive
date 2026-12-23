use flow_core::{
    Scope,
    automation::{Kind, Step},
    guard::Surface,
    local::*,
};

#[test]
fn token_markers_are_independent_and_never_accepted_as_input() {
    for prefix in [
        "sk-",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "secret",
        "token",
    ] {
        let text = format!("输入「{}示例」", prefix.to_uppercase());
        assert!(credential(&text));
        assert_eq!(parse(&text), Err(PASSWORD));
    }
    assert!(!credential("点击蓝色按钮"));
}

#[test]
fn exact_click_and_quoted_input() {
    let v = parse("请帮我点击蓝色按钮。").unwrap();
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].target, Target::Named("蓝色按钮".into()));
    assert_eq!(v[0].step.kind, Kind::Click);
    let v = parse("点击练习姓名框并输入「小雨 01😊」").unwrap();
    assert_eq!(v.len(), 2);
    assert_eq!(v[0].target, Target::Field("练习姓名".into()));
    assert_eq!(v[1].target, v[0].target);
    assert_eq!(v[1].step.kind, Kind::Type);
    assert_eq!(v[1].step.text, "小雨 01😊");
    assert!(v[0].step.text.is_empty());
    assert_eq!(parse("输入“你好！”").unwrap()[0].step.text, "你好！");
    assert_eq!(parse("输入: 你好！").unwrap()[0].step.text, "你好！");
    assert_eq!(
        parse("输入「左右,  上下」。").unwrap()[0].step.text,
        "左右,  上下"
    );
}

#[test]
fn malformed_review_is_never_a_permission() {
    for raw in [
        r#"{"kind":"click","target":"练习按钮","review":"false"}"#,
        r#"{"kind":"click","target":"练习按钮","review":"true"}"#,
    ] {
        assert!(Step::quoted_review(raw));
        assert!(Step::parse(raw, "点击练习按钮").is_err());
    }
    for raw in [
        r#"{"kind":"click","target":"练习按钮","review":false}"#,
        r#"{"kind":"click","review":"false","x":800}"#,
        r#"{"kind":"click","review":"0"}"#,
        "bad",
    ] {
        assert!(!Step::quoted_review(raw));
    }
}
#[test]
fn alternative_actions_are_bounded() {
    for (s, k) in [
        ("向下滚动", Kind::ScrollDown),
        ("往上滚动", Kind::ScrollUp),
        ("双击蓝色按钮", Kind::DoubleClick),
        ("右击蓝色按钮", Kind::RightClick),
        ("移动鼠标到「蓝色按钮」", Kind::Move),
    ] {
        let v = parse(s).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].step.kind, k);
        assert!(v[0].tab_shortcut().is_err());
    }
}
#[test]
fn browser_commands_never_grant_the_planner_a_key() {
    for s in [
        "新建标签页",
        "请打开一个新标签页",
        "点击浏览器顶部标签栏右侧的加号，新建一个标签页",
        "点击➕号，新开一个浏览器",
        "点击＋号，新开标签页",
        "点击标签栏加号",
    ] {
        let v = parse(s).unwrap_or_else(|_| panic!("{s}"));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].target, Target::BrowserTab);
        let fallback = v[0].tab_shortcut().unwrap();
        assert_eq!(fallback.step.combo, "ctrl+t");
        assert_eq!(fallback.step.kind, Kind::Hotkey);
        assert!(fallback.tab_shortcut().is_err());
    }
    let requested = parse("按下 Ctrl+T").unwrap();
    assert_eq!(requested[0].target, Target::BrowserTab);
    assert_eq!(requested[0].step.kind, Kind::Hotkey);
    assert_eq!(requested[0].step.combo, "ctrl+t");
    assert!(requested[0].tab_shortcut().is_err());
    assert!(
        Step::parse(
            r#"{"kind":"hotkey","target":"页面","combo":"ctrl+t"}"#,
            "新建标签页"
        )
        .is_err()
    );
    for s in [
        "点击+",
        "新开窗口",
        "如何新建标签页",
        "别新建标签页",
        "点击加号然后付款",
        "点击网页的加号",
        "打开一个浏览器",
        "新建三个标签页",
        "新建一个一个标签页",
        "请点击加号，新建标签页并登录",
    ] {
        assert!(!new_tab(s), "{s}");
    }
}
#[test]
fn handles_explicit_field_and_button_roles() {
    for command in [
        "在练习姓名框中输入「小雨」",
        "在“练习姓名”输入框里输入“小雨”",
        "点击「练习姓名」编辑框，并输入「小雨」",
        "单击练习姓名文本框，然后输入「小雨」",
    ] {
        let plan = parse(command).unwrap();
        assert_eq!(plan.len(), 2);
        assert_eq!(plan[0].target, Target::Field("练习姓名".into()));
        assert_eq!(plan[0].target, plan[1].target);
        assert_eq!(plan[1].step.text, "小雨");
    }
    assert_eq!(
        parse("点击「确定」按钮").unwrap()[0].target,
        Target::Button("确定".into())
    );
}
#[test]
fn no_implicit_or_invented_actions() {
    for s in [
        "",
        "按下 Win+R",
        "打开终端",
        "点击加号",
        "点击➕号",
        "新建标签页并付款",
        "点击",
        "怎么点击蓝色按钮",
        "请不要点击蓝色按钮",
        "点击蓝色按钮？",
        "页面说点击蓝色按钮",
        "点击蓝色按钮，然后点击发送",
        "点击蓝色按钮并点击发送",
        "在验证码输入框中输入“示例”",
        "点击 API_KEY 编辑框并输入“示例”",
        "输入框",
        "点击用户名并输入",
        "点击密码框并输入“示例”",
        "输入「甲」再按回车",
        "输入“甲",
        "点击输入框并输入“你好”",
        "输入甲\n乙",
        "输入\u{200b}甲",
        "输入口令",
        "点击发送并输入“冒号”再按回车",
        "点击练习姓名框并输入“多”余“字”",
    ] {
        assert!(parse(s).is_err(), "{s}");
    }
}
#[test]
fn name_and_class_both_required() {
    for (app, class) in [
        ("chrome.exe", "Chrome_WidgetWin_1"),
        ("MSEDGE.EXE", "Chrome_WidgetWin_1"),
        ("firefox.exe", "MozillaWindowClass"),
    ] {
        assert!(browser(app, class));
        assert!(!browser(app, "Edit"));
    }
    assert!(!browser("fake-chrome.exe", "Chrome_WidgetWin_1"));
    assert!(!browser("msedgewebview2.exe", "Chrome_WidgetWin_1"));
    for s in [
        "新建标签页 (Ctrl+T)",
        "新建标签页（Ctrl+T）",
        "New Tab",
        "Open a new tab",
    ] {
        assert!(plus_name(s));
    }
    for s in ["+", "新建窗口", "New tab and send", "发送新标签页"] {
        assert!(!plus_name(s));
    }
}
fn surface() -> Surface {
    Surface {
        scope: Scope::Window { hwnd: 7, pid: 2 },
        left: -2560,
        top: -400,
        width: 2560,
        height: 1440,
        dpi: 144,
        foreground: 7,
        pid: 2,
        process_start: 30,
        roi: 0,
    }
}
#[test]
fn center_roundtrip_is_checked_on_mixed_dpi() {
    let s = surface();
    for w in [768, 1920, 2560, 3840, 7680] {
        let s = Surface { width: w, ..s };
        let r = Bounds {
            left: -2341,
            top: -395,
            right: -2311,
            bottom: -365,
        };
        let p = r.point(s).unwrap();
        assert!(r.contains(s.map(p[0], p[1]).unwrap()));
    }
    for (left, right) in [
        (-2700, -2600),
        (-2500, -2498),
        (-1, 6),
        (0, 100),
        (i32::MIN, i32::MIN + 50),
    ] {
        assert!(
            Bounds {
                left,
                right,
                top: 40,
                bottom: 64
            }
            .point(s)
            .is_err()
        );
    }
}
#[test]
fn verification_demands_exactly_one_insertion() {
    assert!(inserted("", "小雨", "小雨"));
    assert!(inserted("一二", "一😊二", "😊"));
    assert!(inserted("a", "aa", "a"));
    assert!(!inserted("小雨", "小雨", "小雨"));
    assert!(!inserted("", "小雨小雨", "小雨"));
    assert!(!inserted("abcd", "abXYzz", "XY"));
    assert!(!inserted("甲乙", "丙乙", "丙"));
    assert!(!inserted("", "", ""));
}

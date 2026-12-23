//! Only this test's disposable profile receives test-only UIA actions.
use super::*;

const CHROME: &str = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
const EDGE: &str = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe";
fn run_browser(desk: HDESK, name: &str, exe: &str, scaled: bool) {
    let browser = if exe == EDGE { "Edge" } else { "Chrome" };
    let dir = std::env::temp_dir().join(name);
    fs::create_dir(&dir).unwrap();
    let temp = Temp(dir);
    let practice = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../docs/practice.html");
    assert!(practice.is_file());
    let (practice, options) = if scaled {
        // Populate the page with decoys that look exactly like browser controls.
        let html = fs::read_to_string(practice).unwrap().replace("</body>", r#"<button aria-label="新建标签页">网页内加号</button><div role="tab" aria-selected="true">网页内标签页</div></body>"#);
        let file = temp.0.join("with-decoys.html");
        fs::write(&file, html).unwrap();
        (file, "--force-device-scale-factor=1.5 --force-dark-mode")
    } else {
        (practice, "")
    };
    let url = tauri::Url::from_file_path(practice).unwrap();
    let args = format!(
        r#"--user-data-dir="{}" --no-first-run --no-default-browser-check --disable-background-networking --disable-sync --disable-component-update --disable-default-apps --disable-extensions --host-resolver-rules="MAP * ~NOTFOUND" --window-size=1050,760 {options} --new-window "{url}""#,
        temp.0.display()
    );
    let mut child = Child::launch(name, exe, &args, None);
    child.bind_browser(desk, exe);
    unsafe {
        let client = Client::open().unwrap();
        let (root, blue) = eventually("practice button", || {
            let root = client.0.ElementFromHandle(child.window).ok()?;
            assert_eq!(root.CurrentProcessId().ok()? as u32, child.pid);
            let blue = client
                .named(&root, &Target::Named("蓝色按钮".into()))
                .ok()?;
            (client.practice_count(&root) == Some(0)).then_some((root, blue))
        });
        assert!(client.child_of(&blue, &root, false));
        let scope = flow_core::Scope::Window {
            hwnd: child.window.0 as isize,
            pid: child.pid,
        };
        let instance = crate::native_input::window_start(scope).unwrap();
        if GetForegroundWindow() != child.window {
            assert!(crate::native_input::selected(scope, instance).is_none());
            eprintln!("{browser}: inactive desktop cannot pass the production foreground gate");
        }
        let mut window = RECT::default();
        GetWindowRect(child.window, &mut window).unwrap();
        let surface = Surface {
            scope,
            left: window.left,
            top: window.top,
            width: (window.right - window.left) as u32,
            height: (window.bottom - window.top) as u32,
            foreground: child.window.0 as isize,
            pid: child.pid,
            process_start: instance,
            dpi: windows::Win32::UI::HiDpi::GetDpiForWindow(child.window),
            roi: 0,
        };
        let inspect = |action: &Action| {
            let (first, _) = client
                .observe_window(surface, action, Phase::Locate)
                .expect("initial UIA observation");
            let (fresh, control) = client
                .observe_window(surface, action, Phase::Recheck)
                .expect("second UIA observation");
            assert!(first == fresh);
            let [x, y] = fresh.point;
            let pixel = surface.map(x, y).unwrap();
            let pt = POINT {
                x: pixel.0,
                y: pixel.1,
            };
            assert_eq!(GetAncestor(WindowFromPoint(pt), GA_ROOT), child.window);
            let mut client_area = RECT::default();
            GetClientRect(child.window, &mut client_area).unwrap();
            let mut rel = pt;
            windows::Win32::Graphics::Gdi::ScreenToClient(child.window, &mut rel)
                .ok()
                .unwrap();
            assert!(windows::Win32::Graphics::Gdi::PtInRect(&client_area, rel).as_bool());
            client
                .check_hit(&control, pixel)
                .expect("UIA element at dispatch pixel");
            (fresh, control)
        };
        let click = local::parse("点击蓝色按钮").unwrap().remove(0);
        let (pre, control) = inspect(&click);
        assert_eq!(id(&control).unwrap(), id(&blue).unwrap());
        let [x, y] = pre.point;
        let blue_pt = surface.map(x, y).unwrap();
        let actions = local::parse("点击练习姓名框并输入「小雨 01」").unwrap();
        let (edit_pre, field) = inspect(&actions[0]);
        assert!(client.check_hit(&field, blue_pt).is_err());
        eprintln!(
            "{browser}: repeated UIA identity, client rectangle, hit testing and mismatched target checks passed"
        );
        assert!(!client.child_of(&blue, &root, true));
        assert_eq!(blue.CurrentControlType().unwrap(), UIA_ButtonControlTypeId);
        let page = client.page(&root).unwrap();
        assert!(client.child_of(&blue, &page, false));
        if scaled {
            let f = client
                .by(UIA_NamePropertyId, VARIANT::from("新建标签页"))
                .unwrap();
            let decoys = client.find(&page, &f, 8).unwrap();
            assert!(
                decoys
                    .iter()
                    .any(|e| e.CurrentControlType().ok() == Some(UIA_ButtonControlTypeId))
            );
            assert!(decoys.iter().all(|e| !client.child_of(e, &root, true)));
            eprintln!("{browser}: extra in-page add-tab button excluded at 1.5 scale");
        }
        let start = Instant::now();
        let (before, _) = client.tabs(&root).unwrap();
        assert_eq!(before.ids.len(), 1);
        let plus = client.plus(&root).unwrap().expect("browser add-tab button");
        assert!(client.child_of(&plus, &root, true));
        eprintln!(
            "{browser}: identified browser tab, add button and practice page in {:?}",
            start.elapsed()
        );
        blue.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            .unwrap()
            .Invoke()
            .unwrap();
        eventually("counter = 1", || {
            (client.practice_count(&root) == Some(1)).then_some(())
        });
        let (post, _) = client
            .observe_window(surface, &click, Phase::After)
            .unwrap();
        assert!(pre.verified(&post, &click));
        field.SetFocus().unwrap();
        eventually("verified field focus", || {
            let (post, _) = client
                .observe_window(surface, &actions[0], Phase::After)
                .ok()?;
            edit_pre.verified(&post, &actions[0]).then_some(())
        });
        let typing = inspect(&actions[1]).0;
        let focused = local::parse("输入「小雨 01」").unwrap().remove(0);
        assert!(typing.same_element(&inspect(&focused).0));
        assert!(client.child_of(&field, &page, false));
        let edit = field
            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .unwrap();
        assert!(edit.CurrentValue().unwrap().is_empty());
        edit.SetValue(&BSTR::from("小雨 01")).unwrap();
        eventually("exact text", || {
            local::inserted("", &edit.CurrentValue().ok()?.to_string(), "小雨 01").then_some(())
        });
        let (after, _) = client
            .observe_window(surface, &actions[1], Phase::After)
            .unwrap();
        assert!(typing.verified(&after, &actions[1]));
        let text = field
            .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            .unwrap();
        let content = text.DocumentRange().unwrap();
        content.Select().unwrap();
        eventually("prevent overwrite", || {
            (insertion_point(&field) == Err(SELECTION)).then_some(())
        });
        assert!(matches!(
            client.observe_window(surface, &actions[1], Phase::Locate),
            Err(SELECTION)
        ));
        content
            .MoveEndpointByRange(
                TextPatternRangeEndpoint_Start,
                &content,
                TextPatternRangeEndpoint_End,
            )
            .unwrap();
        content.Select().unwrap();
        eventually("verified insertion point", || insertion_point(&field).ok());
        assert_eq!(edit.CurrentValue().unwrap().to_string(), "小雨 01");
        assert_eq!(client.practice_count(&root), Some(1));
        eprintln!("{browser}: practice counter 0 -> 1 and exact Chinese field value verified");
        let new_tab = local::parse("点击➕号，新开一个浏览器").unwrap().remove(0);
        let (tab_pre, check) = inspect(&new_tab);
        assert!(!tab_pre.shortcut);
        let chord = local::parse("按下 Ctrl+T").unwrap().remove(0);
        let chord_check = inspect(&chord).0;
        assert!(chord_check.shortcut && chord_check.role == UIA_TabItemControlTypeId.0);
        assert_eq!(id(&check).unwrap(), id(&plus).unwrap());
        check
            .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            .unwrap()
            .Invoke()
            .unwrap();
        eventually("one new active tab", || {
            before.one_more(&client.tabs(&root).ok()?.0).then_some(())
        });
        assert_eq!(client.tabs(&root).unwrap().0.ids.len(), 2);
        let (tab_post, _) = client
            .observe_window(surface, &new_tab, Phase::After)
            .unwrap();
        assert!(tab_pre.verified(&tab_post, &new_tab));
        eprintln!("{browser}: one new active browser tab, original retained");
    }
}

#[test]
#[ignore = "explicit isolated Chrome fixture, does not use an existing user profile"]
fn isolated_chrome_controls() {
    isolated(|desk, name| run_browser(desk, name, CHROME, false));
}
#[test]
#[ignore = "explicit private Chrome profile with page decoys, 1.5 scale and dark mode"]
fn isolated_chrome_scaled() {
    isolated(|desk, name| run_browser(desk, name, CHROME, true));
}

#[test]
#[ignore = "explicit isolated Edge fixture, does not use an existing user profile"]
fn isolated_edge_controls() {
    isolated(|desk, name| run_browser(desk, name, EDGE, false));
}

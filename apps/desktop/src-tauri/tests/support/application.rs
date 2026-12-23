//! Run a built MSVC executable in Waiting mode, with a new WebView2 profile.
//! Never start Flow, select a source, sign in or open an audio device.
use super::*;
use std::collections::BTreeMap;

fn app_environment(temp: &Temp) -> Vec<u16> {
    let mut pairs = BTreeMap::<String, String>::new();
    // Explicit allowlist. Do not inherit the caller's connections or tokens.
    for key in [
        "WINDIR",
        "SYSTEMROOT",
        "SYSTEMDRIVE",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "PROGRAMW6432",
        "PROGRAMDATA",
        "COMMONPROGRAMFILES",
        "COMMONPROGRAMFILES(X86)",
        "PROCESSOR_ARCHITECTURE",
        "NUMBER_OF_PROCESSORS",
        "OS",
    ] {
        if let Ok(v) = std::env::var(key) {
            pairs.insert(key.into(), v);
        }
    }
    for key in [
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "WEBVIEW2_USER_DATA_FOLDER",
    ] {
        let dir = temp.0.join(key);
        fs::create_dir(&dir).unwrap();
        pairs.insert(key.into(), dir.to_str().unwrap().into());
    }
    let win = &pairs["SYSTEMROOT"];
    pairs.insert("PATH".into(), format!(r"{win}\System32;{win}"));
    pairs.insert("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS".into(),r#"--disable-background-networking --disable-component-update --host-resolver-rules="MAP * ~NOTFOUND" --force-renderer-accessibility"#.into());
    let mut block = Vec::new();
    for (k, v) in pairs {
        block.extend(format!("{k}={v}\0").encode_utf16());
    }
    block.push(0);
    block
}

#[test]
#[ignore = "requires a built Windows MSVC release and WebView2, private desktop only"]
fn isolated_application_startup() {
    isolated(|desk, name| {
        waiting_client(desk, name, 1, false, || {
            // Only our first private instance owns F8. A second instance must
            // report the actual conflict, even during its initial render.
            waiting_client(desk, name, 2, true, || {});
        });
        // Exiting the first instance must release its hotkey.
        waiting_client(desk, name, 3, false, || {});
    });
}
fn waiting_client(desk: HDESK, name: &str, index: u8, conflict: bool, while_open: impl FnOnce()) {
    let dir = std::env::temp_dir().join(format!("{name}.{index}"));
    fs::create_dir(&dir).unwrap();
    let temp = Temp(dir);
    let env = app_environment(&temp);
    let exe = PathBuf::from(std::env::var_os("CARGO_TARGET_DIR").expect("set CARGO_TARGET_DIR"))
        .join("x86_64-pc-windows-msvc/release/flowdive.exe");
    assert!(exe.is_file(), "build the MSVC executable first");
    let mut child = Child::launch(name, exe.to_str().unwrap(), "", Some(&env));
    child.window = child.find(desk, Some("FlowdiveTopBar"));
    let main = child.find(desk, None);
    unsafe {
        let client = Client::open().unwrap();
        let (root, quit) = eventually("local home", || {
            let root = client.0.ElementFromHandle(main).ok()?;
            assert_eq!(root.CurrentProcessId().ok()? as u32, child.pid);
            let btn = |label: &str| client.named(&root, &Target::Named(label.into())).ok();
            btn("选择窗口")?;
            btn("打开练习页")?;
            btn("本机操作")?;
            let quit = btn("退出程序")?;
            Some((root, quit))
        });
        let any = |s: &str| {
            !client
                .find(&root, &client.named_like(s).unwrap(), 16)
                .unwrap()
                .is_empty()
        };
        assert!(!any("停止 Flow"));
        assert_eq!(any("注册失败"), conflict);
        assert!(!any("保护不可用"));
        let mut affinity = 0;
        let shield = GetWindowDisplayAffinity(child.window, &mut affinity).is_ok()
            && affinity == WDA_EXCLUDEFROMCAPTURE.0;
        assert!(shield);
        eprintln!(
            "MSVC: local home on WebView2, F8 warning={}, protection warning={}, bar exclusion={shield}",
            any("注册失败"),
            any("保护不可用")
        );
        while_open();
        assert_eq!(any("注册失败"), conflict);
        assert!(client.child_of(&quit, &root, false));
        quit.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            .unwrap()
            .Invoke()
            .unwrap();
        assert_eq!(WaitForSingleObject(child.process.0, 5500), WAIT_OBJECT_0);
        let mut code = 0;
        GetExitCodeProcess(child.process.0, &mut code).unwrap();
        assert_eq!(code, 0);
        assert!(!IsWindow(Some(child.window)).as_bool());
        assert!(!IsWindow(Some(main)).as_bool());
        eprintln!("MSVC: quit via application control, exit code 0 and both HWNDs closed");
    }
}

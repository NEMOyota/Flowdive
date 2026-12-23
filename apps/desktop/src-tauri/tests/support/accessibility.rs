//! Native fixture only. The test desktop is never switched into view. Both
//! windows and the COM reader belong to this test. No hook, WGC or SendInput.
use super::*;
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::Instant,
};
use windows::{
    Win32::{
        Foundation::*,
        System::{
            LibraryLoader::GetModuleHandleW, StationsAndDesktops::*, Threading::GetCurrentThreadId,
        },
        UI::WindowsAndMessaging::*,
    },
    core::{HSTRING, PCWSTR, w},
};
static CLICKS: AtomicUsize = AtomicUsize::new(0);

#[test]
fn tab_evidence_is_not_just_a_different_caption() {
    let a = Tabs {
        ids: vec![vec![1], vec![2]],
        active: vec![1],
    };
    let mut b = a.clone();
    b.active = vec![2];
    assert!(!a.one_more(&b));
    b.ids.push(vec![3]);
    assert!(!a.one_more(&b));
    b.active = vec![3];
    assert!(a.one_more(&b));
    b.ids[0] = vec![5];
    assert!(!a.one_more(&b));
    b.ids.push(vec![4]);
    assert!(!a.one_more(&b));
}

unsafe extern "system" fn fixture_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_COMMAND && w.0 == 101 {
            let n = CLICKS.fetch_add(1, Ordering::SeqCst) + 1;
            let counter = GetDlgItem(Some(h), 102).unwrap_or_default();
            let _ = SetWindowTextW(counter, &HSTRING::from(format!("Flowdive 练习计数 {n}")));
            return LRESULT(0);
        }
        DefWindowProcW(h, msg, w, l)
    }
}
fn window(desktop: isize, ready: mpsc::SyncSender<isize>, finish: mpsc::Receiver<()>) {
    unsafe {
        SetThreadDesktop(HDESK(desktop as _)).unwrap();
        let module = HINSTANCE(GetModuleHandleW(None).unwrap().0);
        let name = w!("FlowdiveFixture");
        let class = WNDCLASSW {
            hInstance: module,
            lpfnWndProc: Some(fixture_proc),
            lpszClassName: name,
            ..Default::default()
        };
        assert_ne!(RegisterClassW(&class), 0);
        let root = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            name,
            w!("Synthetic controls"),
            WS_OVERLAPPEDWINDOW,
            40,
            40,
            520,
            450,
            None,
            None,
            Some(module),
            None,
        )
        .unwrap();
        let child = |class: PCWSTR, label: PCWSTR, y: i32, role: i32, style: u32| {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                label,
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                20,
                y,
                325,
                32,
                Some(root),
                Some(HMENU(role as isize as _)),
                Some(module),
                None,
            )
            .unwrap()
        };
        child(w!("BUTTON"), w!("蓝色按钮"), 10, 101, 0);
        child(w!("STATIC"), w!("Flowdive 练习计数 0"), 55, 102, 0);
        child(w!("STATIC"), w!("练习姓名"), 100, 103, 0);
        child(w!("EDIT"), w!(""), 145, 104, WS_TABSTOP.0);
        child(w!("EDIT"), w!(""), 190, 105, ES_PASSWORD as u32);
        child(w!("BUTTON"), w!("同名"), 235, 106, 0);
        child(w!("BUTTON"), w!("同名"), 280, 107, 0);
        child(w!("BUTTON"), w!("新建标签页 (Ctrl+T)"), 325, 108, 0);
        let _ = ShowWindow(root, SW_SHOWNOACTIVATE);
        ready.send(root.0 as isize).unwrap();
        let start = Instant::now();
        let mut msg = MSG::default();
        while start.elapsed() < Duration::from_secs(14)
            && matches!(finish.try_recv(), Err(mpsc::TryRecvError::Empty))
        {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            thread::sleep(Duration::from_millis(2));
        }
        DestroyWindow(root).unwrap();
        UnregisterClassW(name, Some(module)).unwrap();
    }
}
fn exercise_ui(hwnd: HWND) {
    unsafe {
        let client = Client::open().unwrap();
        let root = client.0.ElementFromHandle(hwnd).unwrap();
        assert_eq!(root.CurrentProcessId().unwrap() as u32, std::process::id());
        let cmd = local::parse("点击蓝色按钮").unwrap().remove(0);
        let button = client.named(&root, &cmd.target).unwrap();
        assert_eq!(
            button.CurrentControlType().unwrap(),
            UIA_ButtonControlTypeId
        );
        let second = client.named(&root, &cmd.target).unwrap();
        assert_eq!(id(&button).unwrap(), id(&second).unwrap());
        assert!(client.child_of(&button, &root, false));
        let rect = button.CurrentBoundingRectangle().unwrap();
        assert!(rect.right - rect.left >= 200 && rect.bottom - rect.top >= 20);
        assert_eq!(
            client.named(&root, &Target::Named("同名".into())).err(),
            Some(AMBIGUOUS)
        );
        assert_eq!(
            client.named(&root, &Target::Named("不存在".into())).err(),
            Some(MISSING)
        );
        let password = client
            .0
            .ElementFromHandle(GetDlgItem(Some(hwnd), 105).unwrap())
            .unwrap();
        assert_eq!(usable(&password), Err(PASSWORD));
        assert!(client.plus(&root).unwrap().is_some());
        assert_eq!(client.practice_count(&root), Some(0));

        // Only test-owned controls are activated by this fixture. These test
        // patterns are never used by the shipped actuator.
        let button_handle = button.CurrentNativeWindowHandle().unwrap();
        assert_eq!(button_handle, GetDlgItem(Some(hwnd), 101).unwrap());
        let invoke = button
            .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            .unwrap();
        invoke.Invoke().unwrap();
        for _ in 0..100 {
            if CLICKS.load(Ordering::SeqCst) > 0 {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(client.practice_count(&root), Some(1));
        let field = client
            .named(&root, &Target::Field("练习姓名".into()))
            .unwrap();
        assert_eq!(
            field.CurrentNativeWindowHandle().unwrap(),
            GetDlgItem(Some(hwnd), 104).unwrap()
        );
        let v = field
            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .unwrap();
        let before = v.CurrentValue().unwrap().to_string();
        v.SetValue(&windows::core::BSTR::from("小雨 01")).unwrap();
        assert!(local::inserted(
            &before,
            &v.CurrentValue().unwrap().to_string(),
            "小雨 01"
        ));
        assert_eq!(CLICKS.load(Ordering::SeqCst), 1);
    }
}

#[test]
#[ignore = "explicit isolated Windows UIA fixture, never runs against the active desktop"]
fn isolated_native_controls() {
    unsafe {
        let name = HSTRING::from(format!(
            "Flowdive.Test.{}.{}",
            std::process::id(),
            GetCurrentThreadId()
        ));
        let old = GetThreadDesktop(GetCurrentThreadId()).unwrap();
        let rights = DESKTOP_CREATEWINDOW.0
            | DESKTOP_READOBJECTS.0
            | DESKTOP_WRITEOBJECTS.0
            | DESKTOP_ENUMERATE.0
            | DESKTOP_CREATEMENU.0;
        let desk = CreateDesktopW(
            &name,
            PCWSTR::null(),
            None,
            DESKTOP_CONTROL_FLAGS(0),
            rights,
            None,
        )
        .unwrap();
        assert_ne!(old, desk);
        let key = desk.0 as isize;
        let (ready, wait) = mpsc::sync_channel(1);
        let (finish, end) = mpsc::channel();
        let owner = thread::spawn(move || window(key, ready, end));
        let reader = thread::spawn(move || {
            SetThreadDesktop(HDESK(key as _)).unwrap();
            let hwnd = wait.recv_timeout(Duration::from_secs(3)).unwrap();
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            let trial = std::panic::catch_unwind(|| exercise_ui(HWND(hwnd as _)));
            CoUninitialize();
            if let Err(e) = trial {
                std::panic::resume_unwind(e);
            }
        });
        let result = reader.join();
        let _ = finish.send(());
        owner.join().unwrap();
        let _ = SetThreadDesktop(old);
        CloseDesktop(desk).unwrap();
        result.unwrap();
    }
}

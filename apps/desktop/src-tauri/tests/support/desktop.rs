//! Windows test helpers. Each job gets a new desktop, distinct browser data
//! and PID-scoped window lookup. We never switch desktops or send input.
#[path = "application.rs"]
mod application;
#[path = "browser.rs"]
mod browser;
use super::*;
use std::{fs, path::PathBuf, thread, time::Instant};
use windows::{
    Win32::{
        Foundation::*,
        System::{JobObjects::*, StationsAndDesktops::*, Threading::*},
        UI::WindowsAndMessaging::*,
    },
    core::{BOOL, BSTR, HSTRING, PCWSTR, PWSTR},
};

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        // Only clean the directory that this invocation atomically created.
        for _ in 0..10 {
            let Ok(p) = self.0.canonicalize() else { return };
            if p.parent() != std::env::temp_dir().canonicalize().ok().as_deref()
                || p.file_name() != self.0.file_name()
                || !p
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("Flowdive.TestUI.")
            {
                return;
            }
            if fs::remove_dir_all(&p).is_ok() {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
        eprintln!("Could not clean the temporary test profile");
    }
}
struct Owned(HANDLE);
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

struct Child {
    job: Option<Owned>,
    process: Owned,
    pid: u32,
    window: HWND,
}
impl Drop for Child {
    fn drop(&mut self) {
        unsafe {
            let mut pid = 0;
            if !self.window.is_invalid()
                && GetWindowThreadProcessId(self.window, Some(&mut pid)) != 0
                && self.pid == pid
                && WaitForSingleObject(self.process.0, 0) == WAIT_TIMEOUT
            {
                let _ = PostMessageW(Some(self.window), WM_CLOSE, WPARAM(0), LPARAM(0));
                WaitForSingleObject(self.process.0, 1800);
            }
            drop(self.job.take());
            WaitForSingleObject(self.process.0, 1600);
        }
    }
}
impl Child {
    fn launch(name: &str, exe: &str, args: &str, environment: Option<&[u16]>) -> Self {
        unsafe {
            let job = Owned(CreateJobObjectW(None, PCWSTR::null()).unwrap());
            let mut limit = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limit.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&limit as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of_val(&limit) as u32,
            )
            .unwrap();
            let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
            let mut cmd = wide(&format!("\"{exe}\" {args}"));
            let mut desktop = wide(name);
            let si = STARTUPINFOW {
                cb: size_of::<STARTUPINFOW>() as u32,
                lpDesktop: PWSTR(desktop.as_mut_ptr()),
                ..Default::default()
            };
            let mut info = PROCESS_INFORMATION::default();
            CreateProcessW(
                &HSTRING::from(exe),
                Some(PWSTR(cmd.as_mut_ptr())),
                None,
                None,
                false,
                CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
                environment.map(|e| e.as_ptr().cast()),
                PCWSTR::null(),
                &si,
                &mut info,
            )
            .unwrap();
            let worker = Owned(info.hThread);
            let child = Self {
                job: Some(job),
                process: Owned(info.hProcess),
                pid: info.dwProcessId,
                window: HWND::default(),
            };
            if let Err(err) =
                AssignProcessToJobObject(child.job.as_ref().unwrap().0, child.process.0)
            {
                let _ = TerminateProcess(child.process.0, 1);
                panic!("cannot isolate child process: {err}");
            }
            assert_ne!(ResumeThread(worker.0), u32::MAX);
            child
        }
    }
}
struct Find {
    pid: u32,
    class: Option<&'static str>,
    found: HWND,
}
impl Child {
    // Edge's launcher can exit after handing the window to a child process.
    // Look exclusively on our private desktop and bind only an image from
    // the test's own Job Object. Keep its handle open until teardown.
    fn bind_browser(&mut self, desk: HDESK, image: &str) {
        let (window, pid, process) = eventually("browser in test job", || unsafe {
            let mut q = Find {
                pid: 0,
                class: Some("Chrome_WidgetWin_1"),
                found: HWND::default(),
            };
            let _ = EnumDesktopWindows(
                Some(desk),
                Some(locate),
                LPARAM((&mut q as *mut Find) as isize),
            );
            if q.found.is_invalid() {
                return None;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(q.found, Some(&mut pid));
            let process = Owned(
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                    false,
                    pid,
                )
                .ok()?,
            );
            let mut mine = BOOL(0);
            IsProcessInJob(process.0, Some(self.job.as_ref()?.0), &mut mine).ok()?;
            if !mine.as_bool() || WaitForSingleObject(process.0, 0) != WAIT_TIMEOUT {
                return None;
            }
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            QueryFullProcessImageNameW(
                process.0,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .ok()?;
            let actual = String::from_utf16(&buf[..len as usize]).ok()?;
            actual
                .eq_ignore_ascii_case(image)
                .then_some((q.found, pid, process))
        });
        self.window = window;
        self.pid = pid;
        self.process = process;
    }
    fn find(&self, desk: HDESK, class: Option<&'static str>) -> HWND {
        eventually("isolated test window", || unsafe {
            assert_eq!(
                WaitForSingleObject(self.process.0, 0),
                WAIT_TIMEOUT,
                "test child exited before showing a window"
            );
            let mut q = Find {
                pid: self.pid,
                class,
                found: HWND::default(),
            };
            let _ = EnumDesktopWindows(
                Some(desk),
                Some(locate),
                LPARAM((&mut q as *mut Find) as isize),
            );
            (!q.found.is_invalid()).then_some(q.found)
        })
    }
}
unsafe extern "system" fn locate(hwnd: HWND, arg: LPARAM) -> BOOL {
    unsafe {
        let query = &mut *(arg.0 as *mut Find);
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if (query.pid == 0 || pid == query.pid) && IsWindowVisible(hwnd).as_bool() {
            let mut name = [0u16; 64];
            let n = GetClassNameW(hwnd, &mut name);
            let role = String::from_utf16_lossy(&name[..n as usize]);
            let matches = match query.class {
                Some(class) => role == class,
                None => {
                    let n = GetWindowTextW(hwnd, &mut name);
                    role != "FlowdiveTopBar"
                        && String::from_utf16_lossy(&name[..n as usize]) == "Flowdive"
                }
            };
            if matches {
                query.found = hwnd;
            }
        }
        BOOL(1)
    }
}

fn eventually<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if let Some(result) = check() {
            return result;
        }
        assert!(Instant::now() < deadline, "timed out on {what}");
        thread::sleep(Duration::from_millis(100));
    }
}

fn isolated(run: impl FnOnce(HDESK, &str) + Send + std::panic::UnwindSafe + 'static) {
    unsafe {
        let name = format!(
            "Flowdive.TestUI.{}.{}.{}",
            std::process::id(),
            GetCurrentThreadId(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let rights = DESKTOP_CREATEWINDOW.0
            | DESKTOP_READOBJECTS.0
            | DESKTOP_WRITEOBJECTS.0
            | DESKTOP_ENUMERATE.0
            | DESKTOP_CREATEMENU.0;
        let desk = CreateDesktopW(
            &HSTRING::from(&name),
            PCWSTR::null(),
            None,
            DESKTOP_CONTROL_FLAGS(0),
            rights,
            None,
        )
        .unwrap();
        let key = desk.0 as isize;
        let result = thread::spawn(move || {
            let desk = HDESK(key as _);
            SetThreadDesktop(desk).unwrap();
            use windows::Win32::UI::HiDpi::*;
            let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            let trial = std::panic::catch_unwind(|| run(desk, &name));
            CoUninitialize();
            if let Err(e) = trial {
                std::panic::resume_unwind(e);
            }
        })
        .join();
        CloseDesktop(desk).unwrap();
        if let Err(e) = result {
            std::panic::resume_unwind(e);
        }
    }
}

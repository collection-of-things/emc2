#![cfg(all(windows, feature = "native-window"))]

use std::{
    env,
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    ptr::null_mut,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND, WAIT_OBJECT_0},
    System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    UI::WindowsAndMessaging::{
        FindWindowW, GetWindowThreadProcessId, PostMessageW, WM_APP, WM_CLOSE, WM_LBUTTONUP,
    },
};

const TRAY: *const u16 = windows_sys::w!("Emc2.GpuiPreview.Tray.v1");
const TITLE: *const u16 = windows_sys::w!("Emc² GPUI Preview (synthetic profile)");
const ADDRESS: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 32145);

fn until<T>(label: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(35);
    loop {
        if let Some(value) = probe() {
            return value;
        }
        assert!(Instant::now() < deadline, "{label}");
        thread::sleep(Duration::from_millis(100));
    }
}

fn tray_window() -> HWND {
    unsafe { FindWindowW(TRAY, std::ptr::null()) }
}

fn frontend_window() -> Option<HWND> {
    let window = unsafe { FindWindowW(std::ptr::null(), TITLE) };
    (!window.is_null()).then_some(window)
}

fn post(hwnd: HWND, msg: u32, param: isize) {
    assert_ne!(unsafe { PostMessageW(hwnd, msg, 0, param) }, 0);
}

fn protected_listener() -> bool {
    let Ok(mut stream) = TcpStream::connect_timeout(&ADDRESS, Duration::from_millis(500)) else {
        return false;
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream
        .write_all(b"GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:32145\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response.starts_with("HTTP/1.1 403 ")
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

struct Frontend {
    pid: u32,
    handle: HANDLE,
}

impl Frontend {
    fn at(hwnd: HWND) -> Self {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        assert_ne!(handle, null_mut());
        Self { pid, handle }
    }
}

impl Drop for Frontend {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.handle) };
    }
}

#[test]
#[ignore = "requires a Windows desktop with Explorer, npm ci, and loopback port 32145 free"]
fn synthetic_tray_hides_reopens_hands_off_and_stops_service() {
    assert!(tray_window().is_null(), "Quit any existing preview tray");
    assert!(TcpStream::connect_timeout(&ADDRESS, Duration::from_millis(500)).is_err());
    let home = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let disposable = tempfile::tempdir().unwrap();
    let node = env::split_paths(&env::var_os("PATH").unwrap())
        .map(|dir| dir.join("node.exe"))
        .find(|node| node.is_file())
        .expect("node.exe on PATH");
    let launch = || {
        let mut process = Command::new(env!("CARGO_BIN_EXE_emc2-preview-tray"));
        process.env_clear();
        process.envs(env::vars_os().filter(|(name, _)| {
            matches!(
                name.to_string_lossy().to_ascii_uppercase().as_str(),
                "PATH" | "SYSTEMROOT" | "WINDIR" | "COMSPEC" | "TEMP" | "TMP" | "USERPROFILE"
            )
        }));
        Process(
            process
                .args([
                    node.as_path(),
                    &home,
                    PathBuf::from(env!("CARGO_BIN_EXE_emc2-gpui-prototype")).as_path(),
                    &disposable.path().join("remote-images"),
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        )
    };
    let mut owner = launch();
    let tray = until("tray never appeared", || {
        let hwnd = tray_window();
        (!hwnd.is_null()).then_some(hwnd)
    });
    until("protected service did not start hidden", || {
        protected_listener().then_some(())
    });
    assert!(frontend_window().is_none());

    post(tray, WM_APP + 1, WM_LBUTTONUP as isize);
    let window = until("tray click did not open the frontend", frontend_window);
    let first = Frontend::at(window);
    let mut duplicate = launch();
    assert!(
        until("duplicate launcher did not hand off", || duplicate
            .0
            .try_wait()
            .unwrap())
        .success()
    );
    assert_eq!(frontend_window(), Some(window));

    post(window, WM_CLOSE, 0);
    until("closed frontend process did not exit", || {
        (unsafe { WaitForSingleObject(first.handle, 0) } == WAIT_OBJECT_0).then_some(())
    });
    assert!(protected_listener(), "the service stopped with the window");

    let mut reopen = launch();
    assert!(
        until("reopen launcher did not hand off", || reopen
            .0
            .try_wait()
            .unwrap())
        .success()
    );
    let reopened = until("tray handoff did not reopen the window", frontend_window);
    assert_ne!(Frontend::at(reopened).pid, first.pid);

    post(tray, WM_CLOSE, 0);
    assert!(
        until("tray did not finish quitting", || owner
            .0
            .try_wait()
            .unwrap())
        .success()
    );
    assert!(frontend_window().is_none());
    assert!(TcpStream::connect_timeout(&ADDRESS, Duration::from_millis(500)).is_err());
}

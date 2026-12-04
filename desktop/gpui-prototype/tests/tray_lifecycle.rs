#![cfg(all(windows, feature = "native-window"))]

use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    ptr::null_mut,
    sync::mpsc,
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
const ELECTRON_ADDRESS: SocketAddr =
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

fn protected_listener(address: SocketAddr) -> bool {
    let Ok(mut stream) = TcpStream::connect_timeout(&address, Duration::from_millis(500)) else {
        return false;
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    write!(
        stream,
        "GET /api/state HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response.starts_with("HTTP/1.1 403 ")
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let tray = tray_window();
            let mut pid = 0;
            if !tray.is_null()
                && unsafe { GetWindowThreadProcessId(tray, &mut pid) } != 0
                && pid == self.0.id()
                && unsafe { PostMessageW(tray, WM_CLOSE, 0, 0) } != 0
            {
                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline {
                    if matches!(self.0.try_wait(), Ok(Some(_))) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
            }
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
    let _electron_port = TcpListener::bind(ELECTRON_ADDRESS).expect("reserve Electron's port");
    let home = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let disposable = tempfile::tempdir().unwrap();
    let node = env::split_paths(&env::var_os("PATH").unwrap())
        .map(|dir| dir.join("node.exe"))
        .find(|node| node.is_file())
        .expect("node.exe on PATH");
    let launch = |stdout| {
        let mut process = Command::new(env!("CARGO_BIN_EXE_emc2-preview-tray"));
        process.env_clear();
        process.envs(env::vars_os().filter(|(name, _)| {
            matches!(
                name.to_string_lossy().to_ascii_uppercase().as_str(),
                "PATH" | "SYSTEMROOT" | "WINDIR" | "COMSPEC" | "USERPROFILE"
            )
        }));
        process
            .env("TEMP", disposable.path())
            .env("TMP", disposable.path());
        Process(
            process
                .args([
                    node.as_path(),
                    &home,
                    PathBuf::from(env!("CARGO_BIN_EXE_emc2-gpui-prototype")).as_path(),
                    &disposable.path().join("remote-images"),
                ])
                .stdin(Stdio::null())
                .stdout(stdout)
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        )
    };
    let mut owner = launch(Stdio::piped());
    let stdout = owner.0.stdout.take().unwrap();
    let (ready, port) = mpsc::channel();
    thread::spawn(move || {
        let mut line = String::new();
        if BufReader::new(stdout).read_line(&mut line).is_ok() {
            let _ = ready.send(line);
        }
    });
    let tray = until("tray never appeared", || {
        let hwnd = tray_window();
        (!hwnd.is_null()).then_some(hwnd)
    });
    let ready = port
        .recv_timeout(Duration::from_secs(35))
        .expect("service did not announce its port");
    let address = SocketAddr::new(
        ELECTRON_ADDRESS.ip(),
        ready
            .trim()
            .strip_prefix("PROFILE_READY ")
            .unwrap()
            .parse()
            .unwrap(),
    );
    assert_ne!(address.port(), 0);
    assert_ne!(address, ELECTRON_ADDRESS);
    assert!(
        protected_listener(address),
        "protected service did not start hidden"
    );
    assert!(frontend_window().is_none());

    post(tray, WM_APP + 1, WM_LBUTTONUP as isize);
    let window = until("tray click did not open the frontend", frontend_window);
    let first = Frontend::at(window);
    let mut duplicate = launch(Stdio::null());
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
    assert!(
        protected_listener(address),
        "the service stopped with the window"
    );

    let mut reopen = launch(Stdio::null());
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
    assert!(TcpStream::connect_timeout(&address, Duration::from_millis(500)).is_err());
    disposable
        .close()
        .expect("remove the disposable tray profile");
}

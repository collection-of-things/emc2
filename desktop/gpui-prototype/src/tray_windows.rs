use base64::{Engine, engine::general_purpose::STANDARD};
use emc2_gpui_prototype::{
    profile_access::ProfileLock,
    tray_lifecycle::{Action, Event, TRAY_CLOSE_OWNER, TRAY_CLOSE_REJECTED, Tray},
};
use serde::Deserialize;
use std::{
    error::Error,
    ffi::OsStr,
    fs,
    io::{self, BufRead, BufReader, Write},
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT,
        WPARAM,
    },
    Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
    System::{
        LibraryLoader::GetModuleHandleW,
        Threading::{CREATE_NO_WINDOW, CreateMutexW},
    },
    UI::{
        Shell::{
            NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
            Shell_NotifyIconW,
        },
        WindowsAndMessaging::*,
    },
};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const CLASS: *const u16 = windows_sys::w!("Emc2.GpuiPreview.Tray.v1");
const MUTEX: *const u16 = windows_sys::w!("Local\\Emc2.GpuiPreview.Tray.v1");
const TRAY_CLICK: u32 = WM_APP + 1;
const OPEN: u32 = WM_APP + 2;
const QUIT: u32 = WM_APP + 3;
const EXPLORER_RESTART: u32 = WM_APP + 4;
const TRAY_INPUT: u32 = WM_APP + 5;
const TICK: usize = 1;
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

fn random() -> io::Result<Zeroizing<[u8; 32]>> {
    let mut bytes = Zeroizing::new([0; 32]);
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            bytes.as_mut_ptr(),
            32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(io::Error::other(
            "Windows could not generate a preview secret.",
        ));
    }
    Ok(bytes)
}

fn token() -> io::Result<Zeroizing<String>> {
    Ok(Zeroizing::new(
        random()?.iter().map(|byte| format!("{byte:02x}")).collect(),
    ))
}

struct Instance(HANDLE);

impl Instance {
    fn start() -> Result<Option<Self>> {
        let (mutex, exists) = unsafe {
            let mutex = CreateMutexW(null(), 0, MUTEX);
            (mutex, GetLastError() == ERROR_ALREADY_EXISTS)
        };
        if mutex.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let instance = Self(mutex);
        if !exists {
            return Ok(Some(instance));
        }
        for _ in 0..50 {
            unsafe {
                let window = FindWindowW(CLASS, null());
                if !window.is_null() {
                    let mut pid = 0;
                    GetWindowThreadProcessId(window, &mut pid);
                    AllowSetForegroundWindow(pid);
                    if PostMessageW(window, OPEN, 0, 0) != 0 {
                        return Ok(None);
                    }
                }
            }
            thread::sleep(Duration::from_millis(100));
        }
        Err("The existing GPUI tray did not respond. Quit it before starting a new preview.".into())
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

struct Config {
    node: PathBuf,
    home: PathBuf,
    frontend: PathBuf,
    preferences: PathBuf,
    profile: Option<PathBuf>,
}

impl Config {
    fn from_args() -> Result<Self> {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        let [node, home, frontend, preferences, rest @ ..] = args.as_slice() else {
            return Err("Start the tray using preview.mjs.".into());
        };
        if rest.len() > 1 || args.iter().any(|arg| !Path::new(arg).is_absolute()) {
            return Err("Invalid GPUI preview paths.".into());
        }
        Ok(Self {
            node: node.into(),
            home: home.into(),
            frontend: frontend.into(),
            preferences: preferences.into(),
            profile: rest.first().map(PathBuf::from),
        })
    }
}

struct SyntheticDirectory(PathBuf);

impl SyntheticDirectory {
    fn create() -> io::Result<Self> {
        let path = std::env::temp_dir().join(format!("emc2-gpui-preview-{}", &token()?[..32]));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for SyntheticDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Deserialize)]
struct Address {
    address: String,
    port: u16,
}

enum Reply {
    Ready(u16),
    Authorized,
}

struct Service {
    child: Child,
    input: Option<ChildStdin>,
    replies: Receiver<Reply>,
    _lock: Option<ProfileLock>,
    _directory: Option<SyntheticDirectory>,
}

impl Service {
    fn start(config: &Config) -> Result<Self> {
        let mut command = Command::new(&config.node);
        command.args(["--import", "tsx"]).current_dir(&config.home);
        let (lock, directory, key) = if let Some(profile) = &config.profile {
            let path = profile.canonicalize()?;
            let lock = ProfileLock::acquire(&path)?;
            if !path.join("mail/mail.sqlite").is_file() {
                return Err("The desktop profile has no existing mail database.".into());
            }
            let key = Zeroizing::new(lock.resolve_install_key()?.as_str().to_owned());
            command
                .arg(config.home.join("profile-service.mjs"))
                .arg(path);
            (Some(lock), None, key)
        } else {
            let directory = SyntheticDirectory::create()?;
            let key = Zeroizing::new(STANDARD.encode(random()?.as_slice()));
            command
                .arg(config.home.join("preview-service.mjs"))
                .arg(&directory.0)
                .env("EMC2_PREVIEW_REGISTERED_CALLBACK", "1");
            (None, Some(directory), key)
        };
        let mut child = command
            .env("MAIL_DESKTOP_TOKEN", token()?.as_str())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
        let input = child.stdin.take();
        let output = child.stdout.take().unwrap();
        let (sender, replies) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output)
                .lines()
                .map_while(std::result::Result::ok)
            {
                let reply = if let Some(data) = line.strip_prefix("PROFILE_READY ") {
                    let Ok(Address {
                        address,
                        port: 32145,
                    }) = serde_json::from_str(data)
                    else {
                        continue;
                    };
                    if address != "127.0.0.1" {
                        continue;
                    }
                    Reply::Ready(32145)
                } else if line == "PROFILE_SESSION" {
                    Reply::Authorized
                } else {
                    continue;
                };
                if sender.send(reply).is_err() {
                    break;
                }
            }
        });
        let mut service = Self {
            child,
            input,
            replies,
            _lock: lock,
            _directory: directory,
        };
        if let Some(lock) = &service._lock {
            lock.keep_locked_in(&service.child)?;
        }
        writeln!(service.input.as_mut().unwrap(), "{}", key.as_str())?;
        Ok(service)
    }

    fn tell(&mut self, operation: &str, token: &str) -> io::Result<()> {
        writeln!(
            self.input
                .as_mut()
                .ok_or_else(|| io::Error::other("Mail service is stopping."))?,
            "{operation} {token}"
        )
    }

    fn drain(&mut self) {
        self.input.take();
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.drain();
        let _ = self.child.wait();
    }
}

struct Host {
    hwnd: HWND,
    config: Config,
    service: Service,
    tray: Tray,
    port: u16,
    window: Option<Child>,
    close_posted: bool,
    pending_token: Option<Zeroizing<String>>,
    deadline: Option<Instant>,
}

impl Host {
    fn event(&mut self, event: Event) -> Result<()> {
        match self.tray.handle(event) {
            Some(Action::Authorize) => {
                let token = token()?;
                self.service.tell("SESSION", &token)?;
                self.pending_token = Some(token);
                self.deadline = Some(Instant::now() + Duration::from_secs(10));
            }
            Some(Action::Launch) => {
                let token = self
                    .pending_token
                    .take()
                    .ok_or("No window session was prepared.")?;
                self.deadline = None;
                let child = Command::new(&self.config.frontend)
                    .current_dir(&self.config.home)
                    .env_remove("MAIL_DATA_KEY")
                    .env("MAIL_DESKTOP_TOKEN", token.as_str())
                    .env("EMC2_PROTOTYPE_PORT", self.port.to_string())
                    .env("EMC2_PREVIEW_IMAGE_PREF", &self.config.preferences)
                    .env(
                        "EMC2_PROTOTYPE_TITLE",
                        if self.config.profile.is_some() {
                            "Emc² GPUI Preview (desktop profile)"
                        } else {
                            "Emc² GPUI Preview (synthetic profile)"
                        },
                    )
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn()?;
                unsafe { AllowSetForegroundWindow(child.id()) };
                self.window = Some(child);
                self.close_posted = false;
            }
            Some(Action::Focus) => {
                if let Some(child) = &self.window {
                    let window = find_frontend(child.id());
                    if !window.is_null() {
                        unsafe {
                            if IsIconic(window) != 0 {
                                ShowWindowAsync(window, SW_RESTORE);
                            }
                            SetForegroundWindow(window);
                        }
                    }
                }
            }
            Some(Action::Revoke) => self.service.tell("REVOKE", token()?.as_str())?,
            Some(Action::RequestClose) => self.request_close(),
            Some(Action::Drain) => {
                self.pending_token.take();
                self.deadline = None;
                self.service.drain();
            }
            None => {}
        }
        Ok(())
    }

    fn request_close(&mut self) {
        if self.close_posted {
            return;
        }
        let Some(child) = &self.window else { return };
        let window = find_frontend(child.id());
        if window.is_null() {
            return;
        }
        unsafe {
            if SetPropW(window, TRAY_CLOSE_OWNER, self.hwnd) != 0 {
                if IsIconic(window) != 0 {
                    ShowWindowAsync(window, SW_RESTORE);
                }
                SetForegroundWindow(window);
                self.close_posted = PostMessageW(window, WM_CLOSE, 0, 0) != 0;
                if !self.close_posted {
                    RemovePropW(window, TRAY_CLOSE_OWNER);
                }
            }
        }
    }

    fn close_rejected(&mut self, pid: u32) -> Result<()> {
        if self.close_posted && self.window.as_ref().is_some_and(|child| child.id() == pid) {
            self.close_posted = false;
            self.event(Event::CloseRejected)?;
        }
        Ok(())
    }

    fn stop_frontend(&mut self) {
        if let Some(mut child) = self.window.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn reap_window(&mut self) -> Result<()> {
        if let Some(window) = &mut self.window {
            if window.try_wait()?.is_some() {
                self.window.take();
                self.event(Event::WindowClosed)?;
            }
        }
        Ok(())
    }

    fn tick(&mut self) -> Result<bool> {
        if let Some(status) = self.service.child.try_wait()? {
            if self.tray != Tray::Quitting || !status.success() {
                return Err(
                    "The preview mail service stopped. Check that port 32145 is free.".into(),
                );
            }
            self.reap_window()?;
            return Ok(self.window.is_some());
        }
        self.reap_window()?;
        if self.tray == Tray::ClosingWindow {
            self.request_close();
        }
        while let Ok(reply) = self.service.replies.try_recv() {
            match reply {
                Reply::Ready(port) => {
                    self.port = port;
                    self.deadline = None;
                    self.event(Event::ServiceReady)?;
                }
                Reply::Authorized => self.event(Event::Authorized)?,
            }
        }
        if self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            return Err("The preview mail service did not respond in time.".into());
        }
        Ok(true)
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.service.drain();
        self.stop_frontend();
    }
}

fn find_frontend(pid: u32) -> HWND {
    unsafe extern "system" fn found(hwnd: HWND, param: LPARAM) -> i32 {
        let found = unsafe { &mut *(param as *mut (u32, HWND)) };
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == found.0 && IsWindowVisible(hwnd) != 0 && GetWindow(hwnd, GW_OWNER).is_null() {
                found.1 = hwnd;
                return 0;
            }
        }
        1
    }
    let mut match_pid = (pid, null_mut());
    unsafe { EnumWindows(Some(found), (&mut match_pid as *mut (u32, HWND)) as LPARAM) };
    match_pid.1
}

unsafe extern "system" fn default_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == TRAY_CLICK {
        unsafe { PostMessageW(hwnd, TRAY_INPUT, w, l) };
        return 0;
    }
    if msg == WM_CLOSE || msg == TASKBAR_CREATED.load(Ordering::Relaxed) && msg != 0 {
        let event = if msg == WM_CLOSE {
            QUIT
        } else {
            EXPLORER_RESTART
        };
        unsafe { PostMessageW(hwnd, event, 0, 0) };
        return 0;
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

struct Shell {
    data: NOTIFYICONDATAW,
}

impl Shell {
    fn new(home: &Path) -> Result<Self> {
        unsafe {
            let module = GetModuleHandleW(null());
            TASKBAR_CREATED.store(
                RegisterWindowMessageW(windows_sys::w!("TaskbarCreated")),
                Ordering::Relaxed,
            );
            if RegisterClassW(&WNDCLASSW {
                hInstance: module,
                lpszClassName: CLASS,
                lpfnWndProc: Some(default_proc),
                ..Default::default()
            }) == 0
            {
                return Err(io::Error::last_os_error().into());
            }
            let window = CreateWindowExW(
                0,
                CLASS,
                null(),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                module,
                null(),
            );
            if window.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            let icon = LoadImageW(
                null_mut(),
                wide(home.join("../../build/icon.ico")).as_ptr(),
                IMAGE_ICON,
                0,
                0,
                LR_LOADFROMFILE | LR_DEFAULTSIZE,
            );
            let mut shell = Self {
                data: NOTIFYICONDATAW {
                    cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: window,
                    uID: 1,
                    uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                    uCallbackMessage: TRAY_CLICK,
                    hIcon: icon,
                    ..Default::default()
                },
            };
            shell.set_tip("Emc² GPUI Preview — Starting", false);
            if icon.is_null()
                || Shell_NotifyIconW(NIM_ADD, &shell.data) == 0
                || SetTimer(window, TICK, 250, None) == 0
            {
                return Err("The GPUI preview could not create its system tray icon.".into());
            }
            Ok(shell)
        }
    }

    fn set_tip(&mut self, tip: &str, update: bool) {
        self.data.szTip.fill(0);
        for (target, unit) in self.data.szTip.iter_mut().take(127).zip(tip.encode_utf16()) {
            *target = unit;
        }
        if update {
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data) };
        }
    }

    fn menu(&self, quitting: bool) -> Option<Event> {
        unsafe {
            let handle = CreatePopupMenu();
            if handle.is_null() {
                return None;
            }
            let flags = MF_STRING | if quitting { MF_GRAYED } else { 0 };
            AppendMenuW(handle, flags, 1, windows_sys::w!("Open"));
            AppendMenuW(handle, flags, 2, windows_sys::w!("Quit"));
            let mut point = POINT::default();
            GetCursorPos(&mut point);
            SetForegroundWindow(self.data.hWnd);
            let command = TrackPopupMenu(
                handle,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                0,
                self.data.hWnd,
                null(),
            );
            PostMessageW(self.data.hWnd, WM_NULL, 0, 0);
            DestroyMenu(handle);
            match command {
                1 => Some(Event::Open),
                2 => Some(Event::Quit),
                _ => None,
            }
        }
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        unsafe {
            KillTimer(self.data.hWnd, TICK);
            Shell_NotifyIconW(NIM_DELETE, &self.data);
            if !self.data.hIcon.is_null() {
                DestroyIcon(self.data.hIcon);
            }
            DestroyWindow(self.data.hWnd);
        }
    }
}

pub fn show_error(error: &str) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(error).as_ptr(),
            windows_sys::w!("Emc² GPUI Preview"),
            MB_OK | MB_ICONERROR,
        );
    }
}

pub fn run() -> Result<()> {
    let Some(_instance) = Instance::start()? else {
        return Ok(());
    };
    let config = Config::from_args()?;
    let mut shell = Shell::new(&config.home)?;
    let service = Service::start(&config)?;
    let mut host = Host {
        hwnd: shell.data.hWnd,
        config,
        service,
        tray: Tray::Starting,
        port: 0,
        window: None,
        close_posted: false,
        pending_token: None,
        deadline: Some(Instant::now() + Duration::from_secs(30)),
    };
    loop {
        let mut message = MSG::default();
        let received = unsafe { GetMessageW(&mut message, null_mut(), 0, 0) };
        if received <= 0 {
            if received < 0 {
                return Err(io::Error::last_os_error().into());
            }
            break;
        }
        let was_quitting = host.tray == Tray::Quitting;
        let was_ready = host.port != 0;
        let event = match (message.message, message.lParam as u32) {
            (WM_TIMER, _) if message.wParam == TICK => {
                if !host.tick()? {
                    break;
                }
                None
            }
            (TRAY_INPUT, WM_LBUTTONUP) | (OPEN, _) => Some(Event::Open),
            (TRAY_INPUT, WM_RBUTTONUP) => shell.menu(was_quitting),
            (QUIT, _) => Some(Event::Quit),
            (TRAY_CLOSE_REJECTED, _) => {
                host.close_rejected(message.wParam as u32)?;
                None
            }
            (EXPLORER_RESTART, _) => {
                unsafe { Shell_NotifyIconW(NIM_ADD, &shell.data) };
                None
            }
            _ => {
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
                None
            }
        };
        if let Some(event) = event {
            if matches!(event, Event::Open) {
                host.reap_window()?;
            }
            host.event(event)?;
        }
        if !was_quitting && host.tray == Tray::Quitting {
            shell.set_tip("Emc² GPUI Preview — Finishing mail", true);
        } else if !was_ready && host.port != 0 && !was_quitting {
            shell.set_tip("Emc² GPUI Preview", true);
        }
    }
    Ok(())
}

//! Notifications shown by the operating system. A worker thread owns the
//! connection, because each system can block on first use.

use std::{
    sync::{Arc, mpsc},
    thread::{self, JoinHandle},
};

/// One system notification. `mail` is the message a click opens.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopNotice {
    pub mail: Option<String>,
    pub title: String,
    pub body: String,
    pub sound: bool,
}

/// Called on a system thread when a notification is clicked.
pub type Opened = Arc<dyn Fn(Option<String>) + Send + Sync>;

enum Command {
    Show(DesktopNotice),
    Clear,
}

/// Sends notifications in order. Failures never reach the caller: the inbox
/// already shows the mail, and a missing notification service is normal.
pub struct DesktopNotices {
    commands: Option<mpsc::Sender<Command>>,
    worker: Option<JoinHandle<()>>,
}

impl DesktopNotices {
    pub fn new(opened: Opened) -> Self {
        let (commands, queue) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("desktop-notices".into())
            .spawn(move || {
                let mut center = None;
                for command in queue {
                    if center.is_none() {
                        center = system::Center::connect(opened.clone());
                    }
                    let Some(connected) = &mut center else {
                        continue;
                    };
                    let delivered = match command {
                        Command::Show(notice) => connected.show(&notice),
                        Command::Clear => connected.clear(),
                    };
                    if delivered.is_none() {
                        center = None;
                    }
                }
            })
            .ok();
        Self {
            commands: Some(commands),
            worker,
        }
    }

    pub fn show(&self, notice: DesktopNotice) {
        self.send(Command::Show(notice));
    }

    /// Removes this app's notifications, also from the system's history.
    pub fn clear(&self) {
        self.send(Command::Clear);
    }

    /// Clears everything and waits for it, for a process that is about to end.
    pub fn finish(&mut self) {
        self.clear();
        self.commands.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }

    fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(command);
        }
    }
}

/// Escapes text for the small XML dialects notification services accept.
#[cfg(any(windows, target_os = "linux", test))]
fn escaped(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{fffe}' | '\u{ffff}'))
        .fold(String::with_capacity(text.len()), |mut out, c| {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&apos;"),
                _ => out.push(c),
            }
            out
        })
}

#[cfg(windows)]
mod system {
    use super::{DesktopNotice, Opened, escaped};
    use crate::windows_app_id::APP_ID;
    use std::collections::VecDeque;
    use windows::{
        Data::Xml::Dom::XmlDocument,
        Foundation::TypedEventHandler,
        UI::Notifications::{ToastNotification, ToastNotificationManager, ToastNotifier},
        core::HSTRING,
    };

    /// Clicks only reach toasts this process still holds.
    const HELD: usize = 50;

    pub struct Center {
        notifier: ToastNotifier,
        opened: Opened,
        held: VecDeque<ToastNotification>,
    }

    impl Center {
        pub fn connect(opened: Opened) -> Option<Self> {
            let id = HSTRING::from_wide(unsafe { APP_ID.as_wide() });
            Some(Self {
                notifier: ToastNotificationManager::CreateToastNotifierWithId(&id).ok()?,
                opened,
                held: VecDeque::new(),
            })
        }

        pub fn show(&mut self, notice: &DesktopNotice) -> Option<()> {
            let document = XmlDocument::new().ok()?;
            document.LoadXml(&HSTRING::from(toast_xml(notice))).ok()?;
            let toast = ToastNotification::CreateToastNotification(&document).ok()?;
            let opened = self.opened.clone();
            let mail = notice.mail.clone();
            toast
                .Activated(&TypedEventHandler::new(move |_, _| {
                    opened(mail.clone());
                    Ok(())
                }))
                .ok()?;
            self.notifier.Show(&toast).ok()?;
            self.held.push_back(toast);
            if self.held.len() > HELD {
                self.held.pop_front();
            }
            Some(())
        }

        pub fn clear(&mut self) -> Option<()> {
            self.held.clear();
            let id = HSTRING::from_wide(unsafe { APP_ID.as_wide() });
            ToastNotificationManager::History()
                .ok()?
                .ClearWithId(&id)
                .ok()
        }
    }

    pub(super) fn toast_xml(notice: &DesktopNotice) -> String {
        let body = if notice.body.is_empty() {
            String::new()
        } else {
            format!("<text>{}</text>", escaped(&notice.body))
        };
        let audio = if notice.sound {
            r#"<audio src="ms-winsoundevent:Notification.Mail"/>"#
        } else {
            r#"<audio silent="true"/>"#
        };
        format!(
            r#"<toast><visual><binding template="ToastGeneric"><text>{}</text>{body}</binding></visual>{audio}</toast>"#,
            escaped(&notice.title)
        )
    }
}

#[cfg(target_os = "linux")]
mod system {
    use super::{DesktopNotice, Opened, escaped};
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
        thread,
    };
    use zbus::{blocking, zvariant::Value};

    const SERVICE: &str = "org.freedesktop.Notifications";
    const PATH: &str = "/org/freedesktop/Notifications";

    pub struct Center {
        proxy: blocking::Proxy<'static>,
        shown: Arc<Mutex<HashMap<u32, Option<String>>>>,
    }

    impl Center {
        pub fn connect(opened: Opened) -> Option<Self> {
            let connection = blocking::Connection::session().ok()?;
            let proxy = blocking::Proxy::new(&connection, SERVICE, PATH, SERVICE).ok()?;
            let shown = Arc::new(Mutex::new(HashMap::<u32, Option<String>>::new()));
            let gone = shown.clone();
            // One stream keeps a click ahead of the close that follows it.
            let signals = proxy.receive_all_signals().ok()?;
            thread::Builder::new()
                .name("desktop-notice-signals".into())
                .spawn(move || {
                    for message in signals {
                        let header = message.header();
                        let member = header.member().map(|member| member.as_str());
                        let body = message.body();
                        let (id, clicked) = match member {
                            Some("ActionInvoked") => match body.deserialize::<(u32, String)>() {
                                Ok((id, _)) => (id, true),
                                Err(_) => continue,
                            },
                            Some("NotificationClosed") => match body.deserialize::<(u32, u32)>() {
                                Ok((id, _)) => (id, false),
                                Err(_) => continue,
                            },
                            _ => continue,
                        };
                        let mail = gone.lock().ok().and_then(|mut shown| shown.remove(&id));
                        if let Some(mail) = mail.filter(|_| clicked) {
                            opened(mail);
                        }
                    }
                })
                .ok()?;
            Some(Self { proxy, shown })
        }

        pub fn show(&mut self, notice: &DesktopNotice) -> Option<()> {
            let hints = HashMap::from([
                ("category", Value::from("email.arrived")),
                if notice.sound {
                    ("sound-name", Value::from("message-new-email"))
                } else {
                    ("suppress-sound", Value::from(true))
                },
            ]);
            let id: u32 = self
                .proxy
                .call(
                    "Notify",
                    &(
                        "Emc²",
                        0_u32,
                        "mail-unread",
                        notice.title.as_str(),
                        escaped(&notice.body),
                        vec!["default", "Open"],
                        hints,
                        -1_i32,
                    ),
                )
                .ok()?;
            self.shown.lock().ok()?.insert(id, notice.mail.clone());
            Some(())
        }

        pub fn clear(&mut self) -> Option<()> {
            let shown = std::mem::take(&mut *self.shown.lock().ok()?);
            for id in shown.into_keys() {
                // A notification that already closed is not an error.
                let _: zbus::Result<()> = self.proxy.call("CloseNotification", &(id,));
            }
            Some(())
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use super::{DesktopNotice, Opened};
    use block::{Block, ConcreteBlock};
    use objc::{
        class,
        declare::ClassDecl,
        msg_send,
        rc::autoreleasepool,
        runtime::{BOOL, Class, Object, Sel, YES},
        sel, sel_impl,
    };
    use std::{
        ffi::{CStr, c_char},
        sync::{OnceLock, mpsc},
        time::Duration,
    };

    #[link(name = "UserNotifications", kind = "framework")]
    unsafe extern "C" {}

    const SOUND: usize = 1 << 1;
    const ALERT: usize = 1 << 2;
    const LIST: usize = 1 << 3;
    const BANNER: usize = 1 << 4;
    const MAIL: &str = "mail:";
    static OPENED: OnceLock<Opened> = OnceLock::new();

    pub struct Center {
        center: *mut Object,
        next: u64,
    }

    impl Center {
        pub fn connect(opened: Opened) -> Option<Self> {
            autoreleasepool(|| unsafe {
                // The notification center aborts a process without an app bundle.
                let bundle: *mut Object = msg_send![class!(NSBundle), mainBundle];
                let identifier: *mut Object = msg_send![bundle, bundleIdentifier];
                if identifier.is_null() {
                    return None;
                }
                let class = Class::get("UNUserNotificationCenter")?;
                let center: *mut Object = msg_send![class, currentNotificationCenter];
                if center.is_null() {
                    return None;
                }
                let _ = OPENED.set(opened);
                // The center keeps a weak reference, so this one lives forever.
                let delegate: *mut Object = msg_send![delegate_class()?, new];
                let _: () = msg_send![center, setDelegate: delegate];
                Some(Self { center, next: 0 })
            })
        }

        pub fn show(&mut self, notice: &DesktopNotice) -> Option<()> {
            if !self.allowed() {
                return Some(());
            }
            self.next += 1;
            let identifier = match &notice.mail {
                Some(id) => format!("{MAIL}{id}"),
                None => format!("notice:{}", self.next),
            };
            autoreleasepool(|| unsafe {
                let content: *mut Object = msg_send![class!(UNMutableNotificationContent), new];
                let _: () = msg_send![content, setTitle: string(&notice.title)];
                let _: () = msg_send![content, setBody: string(&notice.body)];
                if notice.sound {
                    let sound: *mut Object = msg_send![class!(UNNotificationSound), defaultSound];
                    let _: () = msg_send![content, setSound: sound];
                }
                let none = std::ptr::null_mut::<Object>();
                let request: *mut Object = msg_send![class!(UNNotificationRequest),
                    requestWithIdentifier: string(&identifier) content: content trigger: none];
                let _: () = msg_send![self.center,
                    addNotificationRequest: request withCompletionHandler: none];
                let _: () = msg_send![content, release];
            });
            Some(())
        }

        pub fn clear(&mut self) -> Option<()> {
            autoreleasepool(|| unsafe {
                let _: () = msg_send![self.center, removeAllDeliveredNotifications];
            });
            Some(())
        }

        /// Asks once; macOS remembers the answer and replies at once after that.
        fn allowed(&self) -> bool {
            let (answer, answered) = mpsc::channel();
            let reply = ConcreteBlock::new(move |granted: BOOL, _: *mut Object| {
                let _ = answer.send(granted == YES);
            })
            .copy();
            autoreleasepool(|| unsafe {
                let _: () = msg_send![self.center,
                    requestAuthorizationWithOptions: ALERT | SOUND completionHandler: &*reply];
            });
            answered
                .recv_timeout(Duration::from_secs(60))
                .unwrap_or_default()
        }
    }

    /// An autoreleased `NSString`.
    unsafe fn string(text: &str) -> *mut Object {
        const UTF8: usize = 4;
        unsafe {
            let value: *mut Object = msg_send![class!(NSString), alloc];
            let value: *mut Object = msg_send![value,
                initWithBytes: text.as_ptr() length: text.len() encoding: UTF8];
            msg_send![value, autorelease]
        }
    }

    /// The delegate receives the completion blocks as plain objects, because
    /// `objc` cannot describe a block in a method signature.
    fn delegate_class() -> Option<&'static Class> {
        extern "C" fn received(
            _: &Object,
            _: Sel,
            _: *mut Object,
            response: *mut Object,
            done: *mut Object,
        ) {
            unsafe {
                let notification: *mut Object = msg_send![response, notification];
                let request: *mut Object = msg_send![notification, request];
                let identifier: *mut Object = msg_send![request, identifier];
                let text: *const c_char = msg_send![identifier, UTF8String];
                if let Some(opened) = OPENED.get()
                    && !text.is_null()
                {
                    let text = CStr::from_ptr(text).to_string_lossy();
                    opened(text.strip_prefix(MAIL).map(str::to_owned));
                }
                (*done.cast::<Block<(), ()>>()).call(());
            }
        }
        /// macOS hides notifications of the app in front unless it asks for
        /// them. The app only sends one then when it should be seen.
        extern "C" fn presented(
            _: &Object,
            _: Sel,
            _: *mut Object,
            notification: *mut Object,
            done: *mut Object,
        ) {
            unsafe {
                let request: *mut Object = msg_send![notification, request];
                let content: *mut Object = msg_send![request, content];
                let sound: *mut Object = msg_send![content, sound];
                let sound = if sound.is_null() { 0 } else { SOUND };
                (*done.cast::<Block<(usize,), ()>>()).call((BANNER | LIST | sound,));
            }
        }
        const NAME: &str = "Emc2NoticeDelegate";
        if let Some(class) = Class::get(NAME) {
            return Some(class);
        }
        let mut class = ClassDecl::new(NAME, class!(NSObject))?;
        unsafe {
            type Handler = extern "C" fn(&Object, Sel, *mut Object, *mut Object, *mut Object);
            class.add_method(
                sel!(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:),
                received as Handler,
            );
            class.add_method(
                sel!(userNotificationCenter:willPresentNotification:withCompletionHandler:),
                presented as Handler,
            );
        }
        Some(class.register())
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod system {
    use super::{DesktopNotice, Opened};

    pub struct Center;

    impl Center {
        pub fn connect(_: Opened) -> Option<Self> {
            None
        }
        pub fn show(&mut self, _: &DesktopNotice) -> Option<()> {
            None
        }
        pub fn clear(&mut self) -> Option<()> {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_text_cannot_add_markup_to_a_notification() {
        assert_eq!(
            escaped("<audio src='x'/> & \"hi\"\u{0}\n"),
            "&lt;audio src=&apos;x&apos;/&gt; &amp; &quot;hi&quot;"
        );
    }

    #[cfg(windows)]
    #[test]
    fn toasts_are_valid_xml_and_silent_unless_asked() {
        use windows::{Data::Xml::Dom::XmlDocument, core::HSTRING};

        let mut notice = DesktopNotice {
            title: "Ada </text><image src=\"https://x.test\"/>".into(),
            body: "Lunch & more".into(),
            ..Default::default()
        };
        let xml = system::toast_xml(&notice);
        assert!(xml.contains(r#"<audio silent="true"/>"#));
        let document = XmlDocument::new().unwrap();
        document.LoadXml(&HSTRING::from(xml)).unwrap();
        let count = |tag: &str| {
            let tags = document.GetElementsByTagName(&HSTRING::from(tag)).unwrap();
            tags.Length().unwrap()
        };
        assert_eq!(count("text"), 2);
        assert_eq!(count("image"), 0);
        notice.sound = true;
        assert!(!system::toast_xml(&notice).contains("silent"));
    }
}

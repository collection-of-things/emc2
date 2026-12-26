//! What a new-mail notice says and which arrivals deserve one. Shared by the
//! window and the Windows tray, so both apply the same preferences.

use serde::Deserialize;

use crate::{
    desktop_notice::DesktopNotice,
    sidebar_layout::{NotificationPrefs, NotificationSound},
};

/// Shown instead of mail details, in privacy mode or when every detail is off.
pub const GENERIC_NOTICE: &str = "1 new unread email.";
/// Most separate system notifications for one sync. The rest share one line.
const DESKTOP_LIMIT: usize = 3;

/// The plain, length-limited fields the mail service prepares for a notice.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct NoticeMail {
    pub id: String,
    #[serde(default)]
    pub sender: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub preview: String,
}

impl NoticeMail {
    /// Synthetic mail for the preview button in Settings.
    pub fn sample() -> Self {
        Self {
            id: String::new(),
            sender: "Sample sender".into(),
            subject: "Sample subject".into(),
            preview: "A short sample email preview.".into(),
        }
    }
}

/// One entry of the mail service's in-memory arrival journal.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct MailArrival {
    pub sequence: u64,
    pub mail: NoticeMail,
}

/// Remembers how far the journal was read, so nothing is announced twice.
#[derive(Default)]
pub struct ArrivalCursor(Option<u64>);

impl ArrivalCursor {
    /// Arrivals since the last call. The first call only sets the baseline:
    /// mail that came before the window opened is already on screen.
    pub fn fresh(&mut self, total: u64, arrivals: Vec<MailArrival>) -> Vec<NoticeMail> {
        let Some(seen) = self.0.replace(total) else {
            return Vec::new();
        };
        // A restarted service counts from zero again.
        let seen = if total < seen { 0 } else { seen };
        arrivals
            .into_iter()
            .filter(|arrival| arrival.sequence > seen)
            .map(|arrival| arrival.mail)
            .collect()
    }
}

/// The title and optional second line of a new-mail notice.
pub fn notice_lines(
    prefs: &NotificationPrefs,
    privacy: bool,
    mail: &NoticeMail,
) -> (String, Option<String>) {
    let mut lines = [
        (prefs.sender, &mail.sender),
        (prefs.subject, &mail.subject),
        (prefs.preview, &mail.preview),
    ]
    .into_iter()
    .filter_map(|(on, text)| (on && !privacy && !text.is_empty()).then_some(text.as_str()));
    let Some(title) = lines.next() else {
        return (GENERIC_NOTICE.into(), None);
    };
    let detail = lines.collect::<Vec<_>>().join(" · ");
    (title.to_owned(), (!detail.is_empty()).then_some(detail))
}

/// System notifications for one batch of arrivals. Only the first may sound.
pub fn desktop_notices(
    prefs: &NotificationPrefs,
    privacy: bool,
    mail: &[NoticeMail],
) -> Vec<DesktopNotice> {
    let shown = if mail.len() > DESKTOP_LIMIT + 1 {
        DESKTOP_LIMIT
    } else {
        mail.len()
    };
    let mut notices: Vec<_> = mail[mail.len() - shown..]
        .iter()
        .map(|mail| {
            let (title, body) = notice_lines(prefs, privacy, mail);
            DesktopNotice {
                mail: (prefs.open_mail && !mail.id.is_empty()).then(|| mail.id.clone()),
                title,
                body: body.unwrap_or_default(),
                sound: false,
            }
        })
        .collect();
    if shown < mail.len() {
        notices.push(DesktopNotice {
            title: format!("{} more new emails", mail.len() - shown),
            ..Default::default()
        });
    }
    if let Some(first) = notices.first_mut() {
        first.sound = prefs.sound == NotificationSound::System;
    }
    notices
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arrival(sequence: u64) -> MailArrival {
        MailArrival {
            sequence,
            mail: NoticeMail {
                id: format!("m{sequence}"),
                ..NoticeMail::sample()
            },
        }
    }

    fn ids(mail: &[NoticeMail]) -> Vec<&str> {
        mail.iter().map(|mail| mail.id.as_str()).collect()
    }

    #[test]
    fn arrivals_are_announced_once_and_survive_a_service_restart() {
        let mut cursor = ArrivalCursor::default();
        assert!(cursor.fresh(2, vec![arrival(1), arrival(2)]).is_empty());
        assert!(cursor.fresh(2, vec![arrival(1), arrival(2)]).is_empty());
        let next = cursor.fresh(4, vec![arrival(2), arrival(3), arrival(4)]);
        assert_eq!(ids(&next), ["m3", "m4"]);
        assert_eq!(ids(&cursor.fresh(1, vec![arrival(1)])), ["m1"]);
        assert!(cursor.fresh(1, vec![arrival(1)]).is_empty());
    }

    #[test]
    fn details_follow_their_switches_and_privacy_hides_them() {
        let mail = NoticeMail::sample();
        let mut prefs = NotificationPrefs::default();
        let generic = (GENERIC_NOTICE.to_owned(), None);
        assert_eq!(notice_lines(&prefs, false, &mail), generic);
        prefs.subject = true;
        prefs.preview = true;
        assert_eq!(
            notice_lines(&prefs, false, &mail),
            (
                "Sample subject".into(),
                Some("A short sample email preview.".into())
            )
        );
        prefs.sender = true;
        assert_eq!(
            notice_lines(&prefs, false, &mail),
            (
                "Sample sender".into(),
                Some("Sample subject · A short sample email preview.".into())
            )
        );
        assert_eq!(notice_lines(&prefs, true, &mail), generic);
        assert_eq!(notice_lines(&prefs, false, &NoticeMail::default()), generic);
    }

    #[test]
    fn a_large_batch_becomes_a_few_notifications_with_one_sound() {
        let prefs = NotificationPrefs::default();
        let batch = |count| (1..=count).map(|n| arrival(n).mail).collect::<Vec<_>>();
        assert!(desktop_notices(&prefs, false, &[]).is_empty());
        let few = desktop_notices(&prefs, false, &batch(4));
        assert_eq!(few.len(), 4);
        assert_eq!(few.iter().filter(|notice| notice.sound).count(), 1);
        assert_eq!(few[0].mail.as_deref(), Some("m1"));

        let many = desktop_notices(&prefs, false, &batch(20));
        assert_eq!(many.len(), 4);
        assert_eq!(many[0].mail.as_deref(), Some("m18"));
        assert_eq!(many[3].title, "17 more new emails");
        assert_eq!(many[3].mail, None);

        let quiet = NotificationPrefs {
            sound: NotificationSound::Custom,
            open_mail: false,
            ..prefs
        };
        let quiet = desktop_notices(&quiet, false, &batch(2));
        assert!(
            quiet
                .iter()
                .all(|notice| !notice.sound && notice.mail.is_none())
        );
    }
}

//! The Settings rail: the Electron app's five groups and fourteen sections.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    Connections,
    Mail,
    Assistants,
    Preferences,
    System,
}

impl Group {
    pub const ALL: [Self; 5] = [
        Self::Connections,
        Self::Mail,
        Self::Assistants,
        Self::Preferences,
        Self::System,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Connections => "Connections",
            Self::Mail => "Mail",
            Self::Assistants => "Assistants",
            Self::Preferences => "Preferences",
            Self::System => "System",
        }
    }

    pub fn sections(self) -> impl Iterator<Item = Section> {
        Section::ALL
            .into_iter()
            .filter(move |section| section.group() == self)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Accounts,
    Agents,
    PhoneAccess,
    Connections,
    Inbox,
    Sorting,
    Templates,
    Reminders,
    Notifications,
    Interaction,
    Privacy,
    Appearance,
    Branding,
    About,
}

impl Section {
    pub const ALL: [Self; 14] = [
        Self::Accounts,
        Self::Agents,
        Self::PhoneAccess,
        Self::Connections,
        Self::Inbox,
        Self::Sorting,
        Self::Templates,
        Self::Reminders,
        Self::Notifications,
        Self::Interaction,
        Self::Privacy,
        Self::Appearance,
        Self::Branding,
        Self::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Accounts => "Accounts",
            Self::Agents => "AI and agents",
            Self::PhoneAccess => "Phone access",
            Self::Connections => "Google and connections",
            Self::Inbox => "Inbox",
            Self::Sorting => "Sorting and Teach",
            Self::Templates => "Templates and signatures",
            Self::Reminders => "Follow-up reminders",
            Self::Notifications => "Notifications",
            Self::Interaction => "Keyboard and mouse",
            Self::Privacy => "Privacy",
            Self::Appearance => "Appearance",
            Self::Branding => "Sender logos",
            Self::About => "About and storage",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Accounts => "Connect email and check each account’s status.",
            Self::Agents => "Set up assistants, keys and account permissions.",
            Self::PhoneAccess => {
                "Open Emc² securely from your phone through private Tailscale HTTPS."
            }
            Self::Connections => {
                "Set up Google sign-in, Microsoft sign-in and optional sorting providers on this computer."
            }
            Self::Inbox => "Choose your opening view, pinned views and unified inbox accounts.",
            Self::Sorting => "Review the rules you taught Emc² to organize your mail.",
            Self::Templates => "Reuse message text and add a sign-off to your emails.",
            Self::Reminders => "Set the default time and days for no-reply reminders.",
            Self::Notifications => {
                "Manage account alert policies, quiet hours and how notices appear."
            }
            Self::Interaction => "Choose how mail opens and customize your keyboard shortcuts.",
            Self::Privacy => {
                "Choose which names stay hidden or visible when personal information is hidden."
            }
            Self::Appearance => "Choose a comfortable theme, reading layout and window style.",
            Self::Branding => "Fetch and cache company logos for senders.",
            Self::About => "Understand local storage, sync and what happens when the app closes.",
        }
    }

    pub fn group(self) -> Group {
        match self {
            Self::Inbox | Self::Sorting | Self::Templates | Self::Branding | Self::Reminders => {
                Group::Mail
            }
            Self::Appearance | Self::Notifications | Self::Interaction | Self::Privacy => {
                Group::Preferences
            }
            Self::Agents => Group::Assistants,
            Self::About => Group::System,
            Self::Accounts | Self::PhoneAccess | Self::Connections => Group::Connections,
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Accounts => "accounts",
            Self::Agents => "agents",
            Self::PhoneAccess | Self::Connections => "plug",
            Self::Inbox => "inbox",
            Self::Sorting => "filter",
            Self::Templates => "drafts",
            Self::Reminders | Self::Notifications => "updates",
            Self::Interaction => "keyboard",
            Self::Privacy => "eye",
            Self::Appearance => "palette",
            Self::Branding => "image",
            Self::About => "info",
        }
    }

    pub fn matches_filter(self, query: &str) -> bool {
        let needle = query.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return true;
        }
        self.label().to_ascii_lowercase().contains(&needle)
            || self.description().to_ascii_lowercase().contains(&needle)
            || self.group().label().to_ascii_lowercase().contains(&needle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_matches_section_label_group_and_description() {
        assert!(Section::Appearance.matches_filter(""));
        assert!(Section::Appearance.matches_filter("theme"));
        assert!(Section::Appearance.matches_filter("preferences"));
        assert!(Section::Accounts.matches_filter("connect"));
        assert!(!Section::About.matches_filter("signatures"));
    }

    #[test]
    fn rail_lists_every_section_once_under_the_electron_groups() {
        let rail: Vec<_> = Group::ALL
            .into_iter()
            .map(|group| {
                (
                    group.label(),
                    group.sections().map(Section::label).collect::<Vec<_>>(),
                )
            })
            .collect();
        assert_eq!(
            rail,
            [
                (
                    "Connections",
                    vec!["Accounts", "Phone access", "Google and connections"]
                ),
                (
                    "Mail",
                    vec![
                        "Inbox",
                        "Sorting and Teach",
                        "Templates and signatures",
                        "Follow-up reminders",
                        "Sender logos"
                    ]
                ),
                ("Assistants", vec!["AI and agents"]),
                (
                    "Preferences",
                    vec![
                        "Notifications",
                        "Keyboard and mouse",
                        "Privacy",
                        "Appearance"
                    ]
                ),
                ("System", vec!["About and storage"]),
            ]
        );
        assert_eq!(
            rail.iter()
                .map(|(_, sections)| sections.len())
                .sum::<usize>(),
            14
        );
    }
}

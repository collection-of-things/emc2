//! The sidebar's saved shape: whether it is shown and which headings are folded.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Heading {
    Workspace,
    Mail,
    Accounts,
}

impl Heading {
    pub const ALL: [Self; 3] = [Self::Workspace, Self::Mail, Self::Accounts];

    fn id(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Mail => "mail",
            Self::Accounts => "accounts",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SidebarLayout {
    pub open: bool,
    folded: [bool; 3],
}

impl Default for SidebarLayout {
    fn default() -> Self {
        Self {
            open: true,
            folded: [false; 3],
        }
    }
}

impl SidebarLayout {
    /// Reads the saved layout; unknown lines are ignored so older files still load.
    pub fn parse(text: &str) -> Self {
        let mut layout = Self::default();
        for line in text.lines().map(str::trim) {
            if line == "closed" {
                layout.open = false;
            } else if let Some(id) = line.strip_prefix("folded ")
                && let Some(index) = Heading::ALL.iter().position(|heading| heading.id() == id)
            {
                layout.folded[index] = true;
            }
        }
        layout
    }

    pub fn serialize(&self) -> String {
        let mut lines = Vec::new();
        if !self.open {
            lines.push("closed".to_owned());
        }
        for heading in Heading::ALL {
            if self.folded(heading) {
                lines.push(format!("folded {}", heading.id()));
            }
        }
        lines.join("\n")
    }

    pub fn folded(&self, heading: Heading) -> bool {
        self.folded[heading as usize]
    }

    pub fn toggle_fold(&mut self, heading: Heading) {
        self.folded[heading as usize] ^= true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_layout_round_trips() {
        let mut layout = SidebarLayout::default();
        layout.open = false;
        layout.toggle_fold(Heading::Mail);
        layout.toggle_fold(Heading::Accounts);
        let text = layout.serialize();
        assert_eq!(text, "closed\nfolded mail\nfolded accounts");
        assert_eq!(SidebarLayout::parse(&text), layout);
    }

    #[test]
    fn unknown_or_empty_files_open_every_heading() {
        let layout = SidebarLayout::parse("folded later\nwide\n");
        assert!(layout.open);
        assert!(
            Heading::ALL
                .into_iter()
                .all(|heading| !layout.folded(heading))
        );
    }
}

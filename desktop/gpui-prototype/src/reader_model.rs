use serde::Deserialize;
use url::Url;

#[derive(Deserialize)]
pub struct Reader {
    pub subject: String,
    pub sender: String,
    pub address: String,
    pub text: String,
    pub nodes: Vec<Node>,
    pub images: Vec<Node>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Node {
    Text {
        text: String,
    },
    Element {
        tag: String,
        children: Vec<Node>,
        href: Option<String>,
        #[serde(default)]
        bold: bool,
        #[serde(default)]
        italic: bool,
    },
    Image {
        source: Option<String>,
        alt: String,
        width: Option<f32>,
        height: Option<f32>,
        tiny: bool,
    },
}

impl Reader {
    pub fn quote_text(&self) -> String {
        fn collect(nodes: &[Node], out: &mut String) {
            for node in nodes {
                match node {
                    Node::Text { text } => out.push_str(text),
                    Node::Element { tag, children, .. } => {
                        let block = matches!(
                            tag.as_str(),
                            "div"
                                | "p"
                                | "h1"
                                | "h2"
                                | "h3"
                                | "h4"
                                | "h5"
                                | "h6"
                                | "pre"
                                | "blockquote"
                                | "li"
                                | "tr"
                                | "hr"
                        );
                        if block && !out.is_empty() && !out.ends_with('\n') {
                            out.push('\n');
                        }
                        collect(children, out);
                        if tag == "br" || block && !out.ends_with('\n') {
                            out.push('\n');
                        }
                    }
                    Node::Image { .. } => {}
                }
            }
        }
        if self.nodes.is_empty() {
            return self.text.clone();
        }
        let mut out = String::new();
        collect(&self.nodes, &mut out);
        out.trim().to_owned()
    }

    pub fn image_sources(&self) -> Vec<String> {
        fn collect(nodes: &[Node], sources: &mut Vec<String>) {
            for node in nodes {
                match node {
                    Node::Element { children, .. } => collect(children, sources),
                    Node::Image {
                        source: Some(source),
                        tiny: false,
                        ..
                    } if sources.len() < 32 && !sources.contains(source) => {
                        sources.push(source.clone())
                    }
                    _ => {}
                }
            }
        }
        let mut sources = Vec::new();
        collect(&self.nodes, &mut sources);
        collect(&self.images, &mut sources);
        sources
    }
}

pub fn browser_url(value: &str) -> Option<Url> {
    if value.len() > 2048
        || value
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return None;
    }
    let (scheme, _) = value.split_once("://")?;
    let url = Url::parse(value).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && scheme.eq_ignore_ascii_case(url.scheme())
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

pub struct ReaderSettings {
    pub privacy: bool,
    saved_images: bool,
    session_images: bool,
}

impl ReaderSettings {
    pub fn new(saved_images: bool) -> Self {
        Self {
            privacy: false,
            saved_images,
            session_images: false,
        }
    }

    pub fn images(&self) -> bool {
        if self.privacy {
            self.session_images
        } else {
            self.saved_images
        }
    }

    pub fn toggle_privacy(&mut self) {
        self.privacy = !self.privacy;
        self.session_images = false;
    }

    pub fn toggle_images(&mut self) -> Option<bool> {
        if self.privacy {
            self.session_images = !self.session_images;
            None
        } else {
            self.saved_images = !self.saved_images;
            Some(self.saved_images)
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reply_quotes_formatted_reader_text() {
        let reader: super::Reader = serde_json::from_str(
            r#"{
            "subject":"","sender":"","address":"","text":"","images":[],
            "nodes":[{"kind":"element","tag":"p","children":[{"kind":"text","text":"First"},
            {"kind":"element","tag":"br","children":[]},{"kind":"text","text":"Second"}]}]
        }"#,
        )
        .unwrap();
        assert_eq!(reader.quote_text(), "First\nSecond");
    }
    use super::*;

    #[test]
    fn preview_image_options_do_not_persist_the_privacy_override() {
        let mut settings = ReaderSettings::new(true);
        assert!(!settings.privacy);
        assert!(settings.images());
        assert_eq!(settings.toggle_images(), Some(false));
        settings.toggle_privacy();
        assert!(!settings.images());
        assert_eq!(settings.toggle_images(), None);
        assert!(settings.images());
        settings.toggle_privacy();
        assert!(!settings.images());
        settings.toggle_privacy();
        assert!(!settings.images());
    }

    #[test]
    fn native_fixture_uses_only_non_tiny_enabled_image_sources() {
        let reader: Reader = serde_json::from_str(r#"{
          "subject":"Fixture", "sender":"••••••••", "address":"••••••••", "text":"",
          "nodes":[{"kind":"element","tag":"p","children":[
            {"kind":"text","text":"Town hall"},
            {"kind":"image","source":"https://images.example.org/pixel","alt":"","tiny":true},
            {"kind":"image","alt":"Blocked","tiny":false},
            {"kind":"image","source":"https://images.example.org/banner","alt":"Banner","tiny":false}
          ]}],
          "images":[{"kind":"image","source":"https://images.example.org/banner","alt":"Repeated","tiny":false}]
        }"#).unwrap();
        assert_eq!(
            reader.image_sources(),
            ["https://images.example.org/banner"]
        );
        assert!(reader.text.is_empty());
        assert!(browser_url("https://example.org/article").is_some());
        assert!(browser_url("http://example.org").is_some());
        for blocked in [
            "javascript:alert(1)",
            "file:///a",
            "//example.org",
            "http:example.org",
            "https://user@example.org",
        ] {
            assert!(browser_url(blocked).is_none(), "{blocked}");
        }
    }
}

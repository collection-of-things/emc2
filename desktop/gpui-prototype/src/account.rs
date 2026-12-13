use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImapSetup<'a> {
    provider: &'static str,
    email: &'a str,
    password: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    username: Option<&'a str>,
    imap_host: &'a str,
    imap_port: u16,
    smtp_host: &'a str,
    smtp_port: u16,
}

pub fn imap_setup(fields: &[String; 7]) -> Result<ImapSetup<'_>, &'static str> {
    imap_setup_for_provider("imap", fields)
}

pub fn imap_setup_for_provider<'a>(
    provider: &'static str,
    fields: &'a [String; 7],
) -> Result<ImapSetup<'a>, &'static str> {
    let [email, password, username, imap, imap_port, smtp, smtp_port] = fields;
    let imap_port = imap_port
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
        .ok_or("Enter an IMAP port from 1 to 65535.")?;
    let smtp_port = match smtp_port.trim() {
        "465" => 465,
        "587" => 587,
        _ => return Err("Use SMTP port 465 or 587."),
    };
    if !email.trim().contains('@')
        || password.is_empty()
        || imap.trim().is_empty()
        || smtp.trim().is_empty()
    {
        return Err("Enter an email address, password, and both server names.");
    }
    Ok(ImapSetup {
        provider,
        email: email.trim(),
        password,
        username: (!username.trim().is_empty()).then_some(username.trim()),
        imap_host: imap.trim(),
        imap_port,
        smtp_host: smtp.trim(),
        smtp_port,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_provider_setup_preserves_provider_id() {
        let fields = [
            "demo@example.test",
            "pass",
            "",
            "imap.gmail.com",
            "993",
            "smtp.gmail.com",
            "465",
        ]
        .map(str::to_owned);
        let input = serde_json::to_value(imap_setup_for_provider("gmail-imap", &fields).unwrap())
            .unwrap();
        assert_eq!(input["provider"], "gmail-imap");
    }

    #[test]
    fn custom_imap_setup_preserves_password_and_validates_ports() {
        let mut fields = [
            " demo@example.test ",
            " pass ",
            "",
            "imap.example.test",
            "993",
            "smtp.example.test",
            "587",
        ]
        .map(str::to_owned);
        let input = serde_json::to_value(imap_setup(&fields).unwrap()).unwrap();
        assert_eq!(input["password"], " pass ");
        assert_eq!(input["email"], "demo@example.test");
        assert_eq!(input["smtpPort"], 587);
        assert!(input.get("username").is_none());
        fields[2] = " demo ".into();
        let input = serde_json::to_value(imap_setup(&fields).unwrap()).unwrap();
        assert_eq!(input["username"], "demo");
        fields[6] = "25".into();
        assert!(imap_setup(&fields).is_err());
    }
}

use lettre::{
    Address,
    transport::smtp::{
        authentication::{Credentials, Mechanism},
        client::{AsyncSmtpConnection, TlsParameters},
        commands::{Data, Mail, Rcpt},
        extension::{ClientId, Extension, MailBodyParameter, MailParameter},
    },
};
use serde_json::Value;

use super::{CONNECT, IO, endpoint, imap, mime, string};
use crate::outbox::Delivery;

pub async fn verify(account: &Value) -> anyhow::Result<()> {
    let _session = tokio::time::timeout(CONNECT, connect(account)).await??;
    Ok(())
}

pub async fn deliver(account: &Value, payload: &Value) -> Delivery {
    let Ok((raw, from, recipients)) = mime::compose(account, payload) else {
        return Delivery::Rejected;
    };
    let mut session = match tokio::time::timeout(CONNECT, connect(account)).await {
        Ok(Ok(session)) => session,
        _ => return Delivery::Rejected,
    };
    let outcome = submit(&mut session, from, recipients, &raw).await;
    drop(session);
    finish_delivery(outcome, async || {
        account["provider"] == "gmail-imap"
            || matches!(
                tokio::time::timeout(IO, imap::save_sent(account, &raw)).await,
                Ok(Ok(()))
            )
    })
    .await
}

async fn finish_delivery(
    outcome: Result<bool, Delivery>,
    copy_sent: impl AsyncFnOnce() -> bool,
) -> Delivery {
    let rejected = match outcome {
        Ok(rejected) => rejected,
        Err(outcome) => return outcome,
    };
    let mut warnings = Vec::new();
    if rejected {
        warnings.push("some recipients were rejected");
    }
    if !copy_sent().await {
        warnings.push("saving a Sent copy failed");
    }
    Delivery::Sent((!warnings.is_empty()).then(|| {
        format!(
            "Email was sent, but {}. Do not resend.",
            warnings.join(" and ")
        )
    }))
}

async fn submit(
    session: &mut AsyncSmtpConnection,
    from: Address,
    recipients: Vec<Address>,
    raw: &[u8],
) -> Result<bool, Delivery> {
    let rejected = match tokio::time::timeout(IO, envelope(session, from, recipients, raw)).await {
        Ok(Ok(rejected)) => rejected,
        Ok(Err(outcome)) => return Err(outcome),
        Err(_) => return Err(Delivery::Unknown),
    };
    match tokio::time::timeout(IO, session.message(raw)).await {
        Ok(Ok(receipt)) if receipt.has_code(250) => Ok(rejected),
        Ok(Err(err)) if rejected_response(&err) => Err(Delivery::Rejected),
        _ => Err(Delivery::Unknown),
    }
}

fn rejected_response(error: &lettre::transport::smtp::Error) -> bool {
    error.is_transient() || error.is_permanent()
}

async fn connect(account: &Value) -> anyhow::Result<AsyncSmtpConnection> {
    let (host, addresses) = endpoint(account, "smtpHost", "smtpPort", 465).await?;
    let direct = addresses[0].port() == 465;
    let tls = TlsParameters::new(host)?;
    let hello = ClientId::Domain("localhost".into());
    let mut session = AsyncSmtpConnection::connect_tokio1(
        addresses.as_slice(),
        Some(CONNECT),
        &hello,
        direct.then(|| tls.clone()),
        None,
    )
    .await?;
    if !direct {
        session.starttls(tls, &hello).await?;
    }
    anyhow::ensure!(session.is_encrypted(), "SMTP TLS required");
    let email = string(&account["email"]).unwrap_or_default();
    let password = string(&account["credentials"]["password"])?;
    let username = account["credentials"]["username"]
        .as_str()
        .filter(|value| !value.is_empty());
    let primary = username.unwrap_or(&email);
    anyhow::ensure!(!primary.is_empty(), "SMTP username unavailable");
    let primary_creds = Credentials::new(primary.to_owned(), password.clone());
    let authed = match session
        .auth(&[Mechanism::Plain, Mechanism::Login], &primary_creds)
        .await
    {
        Ok(resp) if resp.has_code(235) => true,
        _ if username.is_some() && !email.is_empty() && primary != email => {
            let fallback_creds = Credentials::new(email, password);
            session
                .auth(&[Mechanism::Plain, Mechanism::Login], &fallback_creds)
                .await?
                .has_code(235)
        }
        Ok(_) => false,
        Err(err) => return Err(err.into()),
    };
    anyhow::ensure!(authed, "SMTP authentication was not accepted");
    Ok(session)
}

async fn envelope(
    session: &mut AsyncSmtpConnection,
    from: Address,
    recipients: Vec<Address>,
    raw: &[u8],
) -> Result<bool, Delivery> {
    let classify = |error| {
        if rejected_response(&error) {
            Delivery::Rejected
        } else {
            Delivery::Unknown
        }
    };
    let mut options = Vec::new();
    if !from.to_string().is_ascii() || recipients.iter().any(|to| !to.to_string().is_ascii()) {
        if !session
            .server_info()
            .supports_feature(Extension::SmtpUtfEight)
        {
            return Err(Delivery::Rejected);
        }
        options.push(MailParameter::SmtpUtfEight);
    }
    if !raw.is_ascii() {
        if !session
            .server_info()
            .supports_feature(Extension::EightBitMime)
        {
            return Err(Delivery::Rejected);
        }
        options.push(MailParameter::Body(MailBodyParameter::EightBitMime));
    }
    if !session
        .command(Mail::new(Some(from), options))
        .await
        .map_err(classify)?
        .has_code(250)
    {
        return Err(Delivery::Unknown);
    }
    let mut accepted = 0;
    let mut rejected = false;
    for to in recipients {
        match session.command(Rcpt::new(to, vec![])).await {
            Ok(receipt)
                if receipt.has_code(250) || receipt.has_code(251) || receipt.has_code(252) =>
            {
                accepted += 1
            }
            Err(err) if rejected_response(&err) => rejected = true,
            _ => return Err(Delivery::Unknown),
        }
    }
    if accepted == 0 {
        return Err(Delivery::Rejected);
    }
    if !session.command(Data).await.map_err(classify)?.has_code(354) {
        return Err(Delivery::Unknown);
    }
    Ok(rejected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    #[tokio::test]
    async fn classifies_smtp_refusals_and_lost_acceptance() {
        for (recipient_reply, final_reply) in [
            ("550 rejected\r\n", None),
            ("250 accepted\r\n", Some("554 rejected\r\n")),
            ("250 accepted\r\n", None),
            ("250 accepted\r\n", Some("250 delivered\r\n")),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let peer = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                stream
                    .write_all(b"220 synthetic.example.test\r\n")
                    .await
                    .unwrap();
                let mut line = String::new();
                for (command, reply) in [
                    ("EHLO ", "250 synthetic.example.test\r\n"),
                    ("MAIL FROM:", "250 sender accepted\r\n"),
                    ("RCPT TO:", recipient_reply),
                    ("DATA", "354 send data\r\n"),
                ] {
                    if command == "DATA" && recipient_reply.starts_with("550") {
                        return;
                    }
                    line.clear();
                    stream.read_line(&mut line).await.unwrap();
                    assert!(line.starts_with(command));
                    stream.write_all(reply.as_bytes()).await.unwrap();
                }
                loop {
                    line.clear();
                    assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
                    if line == ".\r\n" {
                        break;
                    }
                }
                if let Some(reply) = final_reply {
                    stream.write_all(reply.as_bytes()).await.unwrap();
                }
            });
            let mut session = AsyncSmtpConnection::connect_tokio1(
                address,
                Some(CONNECT),
                &ClientId::Domain("localhost".into()),
                None,
                None,
            )
            .await
            .unwrap();
            let result = submit(
                &mut session,
                "sender@example.test".parse().unwrap(),
                vec!["recipient@example.test".parse().unwrap()],
                b"Subject: Synthetic\r\n\r\nSynthetic body\r\n",
            )
            .await;
            peer.await.unwrap();
            match (recipient_reply, final_reply) {
                ("250 accepted\r\n", None) => assert!(matches!(result, Err(Delivery::Unknown))),
                (_, Some("250 delivered\r\n")) => assert!(matches!(result, Ok(false))),
                _ => assert!(matches!(result, Err(Delivery::Rejected))),
            }
        }
    }

    #[tokio::test]
    async fn sent_copy_failure_does_not_change_the_accepted_delivery_state() {
        let delivery = finish_delivery(Ok(false), async || false).await;
        assert!(matches!(
            delivery,
            Delivery::Sent(Some(warning)) if warning ==
                "Email was sent, but saving a Sent copy failed. Do not resend."
        ));
        let delivery = finish_delivery(Err(Delivery::Unknown), async || {
            panic!("Do not copy an unconfirmed message to Sent")
        })
        .await;
        assert!(matches!(delivery, Delivery::Unknown));
    }
}

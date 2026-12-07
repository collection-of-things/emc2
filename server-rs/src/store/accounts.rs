use super::*;

const CONFLICT: &str = "This email is already connected using another connection method. Keep that connection, or disconnect it before switching. Disconnecting removes its local mail cache.";

impl Store {
    fn matching_imap_account(
        &self,
        db: &Connection,
        account: &Value,
    ) -> Result<Result<Option<Value>, &'static str>> {
        let email = crate::providers::string(&account["email"])?.to_lowercase();
        let mut found = None;
        for current in all(&self.cipher, db, "account")? {
            if crate::providers::string(&current["email"])?.to_lowercase() != email {
                continue;
            }
            if current["provider"] != account["provider"] {
                return Ok(Err(CONFLICT));
            }
            if found.is_none() {
                found = Some(current);
            }
        }
        Ok(Ok(found))
    }

    pub fn check_imap_account(&self, account: &Value) -> Result<Result<(), &'static str>> {
        Ok(self
            .matching_imap_account(&self.reader()?.db, account)?
            .map(|_| ()))
    }

    pub fn connect_imap(&self, input: Value) -> Result<Result<Value, &'static str>> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut account = match self.matching_imap_account(&db, &input)? {
            Ok(old) => old.unwrap_or_else(|| json!({"id":Uuid::new_v4().to_string()})),
            Err(message) => return Ok(Err(message)),
        };
        let id = account["id"]
            .as_str()
            .context("Missing account identity")?
            .to_owned();
        for key in ["email", "provider", "credentials"] {
            account[key] = input[key].clone();
        }
        self.put_record(&db, "account", &id, &account)?;
        db.commit()?;
        Ok(Ok(account))
    }

    pub fn record_reconnect_failure(&self, account: &Value, message: &str) -> Result<()> {
        let id = account["id"].as_str().context("Missing account identity")?;
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(mut current) = get(&self.cipher, &db, "account", id)?
            .filter(|current| crate::providers::same_account(current, account))
        {
            current["error"] = message.into();
            current["syncFailure"] = json!({"kind":"unknown","phase":"sync","code":"UNKNOWN"});
            self.put_record(&db, "account", id, &current)?;
        }
        db.commit()?;
        Ok(())
    }
}

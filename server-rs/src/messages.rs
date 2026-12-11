use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::{Params, Router},
};

use crate::{
    app::Settings,
    drafts::{Write, json_input},
    http::handlers::{error, json_body, unreadable_store},
    outbox::{Dispatch, PAUSED},
    providers::{gmail, imap, is_imap, microsoft, same_account},
    store::Store,
    wire_json,
    workspace_edits::Rejected,
};

pub fn routes(router: &mut Router) {
    router.post(
        "/api/messages/{id}/content",
        crate::message_content::content,
    );
    router.post("/api/messages/{id}/images", crate::message_content::images);
    router.get(
        "/api/messages/{id}/remote-image",
        crate::message_content::remote_image,
    );
    router.post("/api/accounts/{id}/search", crate::provider_search::search);
    router.post(
        "/api/messages/{id}/unsubscribe",
        crate::unsubscribe::confirm,
    );
    router.post("/api/accounts/{id}/sent/sync", sync_sent);
    router.post("/api/messages/{id}/forward", forward);
    router.post(
        "/api/messages/{id}/conversation/expand",
        expand_conversation,
    );
}

async fn sync_sent(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    settings: Inject<Settings>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let bound = json_input(&request).and_then(|input| {
        let fields = input.as_object()?;
        match fields.get("bound") {
            None if fields.is_empty() => Some(50),
            Some(bound) if fields.len() == 1 => crate::drafts::revision(bound)
                .filter(|value| (1..=100).contains(value))
                .map(|value| value as usize),
            _ => None,
        }
    });
    let Some(bound) = bound else {
        return error(
            StatusCode::BAD_REQUEST,
            "Choose a Sent import bound between 1 and 100.",
        );
    };
    match tokio::spawn(async move {
        let account = match tokio::task::spawn_blocking({
            let store = store.clone();
            let id = id.clone();
            move || store.provider_account(&id)
        })
        .await
        {
            Ok(Ok(Some(account))) => account,
            Ok(Ok(None)) => return error(StatusCode::BAD_REQUEST, "Account not found."),
            _ => return unreadable_store(),
        };
        let _work = loop {
            match dispatch.admit() {
                Ok(work) => break work,
                Err(PAUSED) => return error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
                Err(_) => dispatch.wait_until_idle().await,
            }
        };
        match tokio::task::spawn_blocking({
            let store = store.clone();
            move || store.provider_account(&id)
        })
        .await
        {
            Ok(Ok(Some(current))) if same_account(&current, &account) => {}
            Ok(Ok(_)) => return error(StatusCode::CONFLICT, "Account changed before import."),
            _ => return unreadable_store(),
        }
        let result = if account["provider"] == "gmail" {
            gmail::sent(&store, &settings, &account, bound).await.ok()
        } else if account["provider"] == "microsoft" {
            microsoft::sent(&store, &settings, &account, bound).await.ok()
        } else if is_imap(&account) {
            imap::sent(&account, bound).await.ok()
        } else {
            None
        };
        match tokio::task::spawn_blocking(move || store.save_sent_evidence(&account, bound, result))
            .await
        {
            Ok(Ok(coverage)) => json_body(wire_json::encode(&coverage)),
            Ok(Err(result)) if result.is::<Rejected>() => {
                let rejected = result.downcast::<Rejected>().unwrap();
                error(rejected.0, rejected.1)
            }
            _ => unreadable_store(),
        }
    })
    .await
    {
        Ok(response) => response,
        Err(_) => unreadable_store(),
    }
}

async fn expand_conversation(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    settings: Inject<Settings>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    if !json_input(&request)
        .is_some_and(|input| input.as_object().is_some_and(|input| input.is_empty()))
    {
        return error(
            StatusCode::BAD_REQUEST,
            "Invalid conversation expansion request.",
        );
    }
    match tokio::spawn(async move {
        let (account, mail) = match tokio::task::spawn_blocking({
            let store = store.clone();
            let id = id.clone();
            move || store.conversation_source(&id)
        })
        .await
        {
            Ok(Ok(source)) => source,
            Ok(Err(result)) if result.is::<Rejected>() => {
                let rejected = result.downcast::<Rejected>().unwrap();
                return error(rejected.0, rejected.1);
            }
            _ => return unreadable_store(),
        };
        if account["provider"] != "gmail"
            || !mail["threadId"]
                .as_str()
                .is_some_and(|thread| !thread.is_empty())
        {
            return error(
                StatusCode::BAD_REQUEST,
                "On-demand expansion requires a Gmail conversation.",
            );
        }
        let _work = loop {
            match dispatch.admit() {
                Ok(work) => break work,
                Err(PAUSED) => return error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
                Err(_) => dispatch.wait_until_idle().await,
            }
        };
        match tokio::task::spawn_blocking({
            let store = store.clone();
            let id = id.clone();
            move || store.conversation_source(&id)
        })
        .await
        {
            Ok(Ok((current, source)))
                if same_account(&current, &account) && source["threadId"] == mail["threadId"] => {}
            Ok(Err(result)) if !result.is::<Rejected>() => return unreadable_store(),
            Err(_) => return unreadable_store(),
            _ => {
                return error(
                    StatusCode::CONFLICT,
                    "Account or source changed before conversation expansion.",
                );
            }
        };
        let messages = match gmail::thread(&store, &settings, &account, &mail["threadId"]).await {
            Ok(messages) => messages,
            Err(_) => {
                return error(
                    StatusCode::BAD_REQUEST,
                    "Conversation could not be expanded.",
                );
            }
        };
        match tokio::task::spawn_blocking(move || {
            store.save_conversation(&account, messages)?;
            store.conversation(&id)
        })
        .await
        {
            Ok(Ok(Some(value))) => json_body(wire_json::encode(&value)),
            Ok(Ok(None)) => error(StatusCode::BAD_REQUEST, "Message not found."),
            Ok(Err(result)) if result.is::<Rejected>() => {
                let rejected = result.downcast::<Rejected>().unwrap();
                error(rejected.0, rejected.1)
            }
            _ => unreadable_store(),
        }
    })
    .await
    {
        Ok(response) => response,
        Err(_) => unreadable_store(),
    }
}

async fn forward(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
) -> Response {
    match tokio::task::spawn_blocking(move || dispatch.while_running(|| store.forward(&id))).await {
        Ok(Some(Ok(Write::Saved(draft)))) => {
            let mut response = json_body(wire_json::encode(&draft));
            *response.status_mut() = StatusCode::CREATED;
            response
        }
        Ok(Some(Ok(Write::Limit))) => error(
            StatusCode::CONFLICT,
            "Draft limit reached. Explicitly delete a draft before creating another.",
        ),
        Ok(Some(Ok(Write::AccountMissing))) => error(StatusCode::NOT_FOUND, "Account not found."),
        Ok(Some(Ok(Write::AttachmentChanged))) => error(
            StatusCode::BAD_REQUEST,
            "Attachment identity changed or belongs to another account. Choose the file again.",
        ),
        Ok(Some(Err(result))) if result.is::<Rejected>() => {
            let rejected = result.downcast::<Rejected>().unwrap();
            error(rejected.0, rejected.1)
        }
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        _ => unreadable_store(),
    }
}

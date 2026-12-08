import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import type { Server } from "node:http";
import { Readable } from "node:stream";
import type { Mail } from "../shared/types.js";
import type { StoredAccount } from "./store.js";

const dir = mkdtempSync(path.join(tmpdir(), "emc2-microsoft-test-"));
process.env.MAIL_DATA_DIR = dir;
process.env.MAIL_DATA_KEY = Buffer.alloc(32, 7).toString("base64");
process.env.MAIL_DESKTOP_TOKEN = "desktop-test-token";
process.env.MICROSOFT_CLIENT_ID = "ms-client-id-test";
process.env.MICROSOFT_CLIENT_SECRET = "super-secret-ms-value-never-leak";
process.env.MICROSOFT_TENANT_ID = "common";

const { microsoftApi, microsoftOAuthError, microsoftTenant, MicrosoftApiError } = await import("./microsoft-api.js");
const { providers, SyncError } = await import("./providers.js");
const { Outbox } = await import("./outbox.js");
const { all, get, put, remove } = await import("./store.js");
const { startServer } = await import("./index.js");
const { storeAttachmentBytes } = await import("./attachment-bytes.js");
const { replyReminders } = await import("./reply-reminders.js");

let server: Server;
let baseUrl: string;
let csrf: string;
const originalFetch = microsoftApi.fetch;

const headers = () => ({
  "x-desktop-token": process.env.MAIL_DESKTOP_TOKEN!,
  "x-csrf-token": csrf,
  "Content-Type": "application/json",
});

function rawMime(from: string, to: string, subject: string, body: string, messageId: string) {
  return [
    `From: ${from}`,
    `To: ${to}`,
    `Subject: ${subject}`,
    `Message-ID: <${messageId}@example.test>`,
    `Date: Mon, 01 Jan 2026 10:00:00 +0000`,
    `Content-Type: text/plain; charset=utf-8`,
    ``,
    body,
  ].join("\r\n");
}

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

before(async () => {
  server = await startServer(0);
  const address = server.address();
  assert.ok(address && typeof address === "object");
  baseUrl = `http://127.0.0.1:${address.port}`;
  const res = await fetch(`${baseUrl}/api/csrf`, {
    headers: { "x-desktop-token": process.env.MAIL_DESKTOP_TOKEN! },
  });
  const data = (await res.json()) as { csrf: string };
  csrf = data.csrf;
});

after(() => {
  microsoftApi.fetch = originalFetch;
  server?.close();
  rmSync(dir, { recursive: true, force: true });
});

test("microsoftTenant validates safe tenant values and rejects malformed ones", () => {
  assert.equal(microsoftTenant("common"), "common");
  assert.equal(microsoftTenant("consumers"), "consumers");
  assert.equal(microsoftTenant("organizations"), "organizations");
  assert.equal(microsoftTenant("contoso.onmicrosoft.com"), "contoso.onmicrosoft.com");
  assert.throws(() => microsoftTenant("../evil"), /tenant/i);
  assert.throws(() => microsoftTenant("bad/tenant"), /tenant/i);
});

test("microsoftOAuthError explains tenant, consent, conditional access, and cancellation without leaking secrets", () => {
  const admin = microsoftOAuthError("interaction_required", "AADSTS90094: Admin consent required secret=super-secret-ms-value-never-leak");
  assert.match(admin, /administrator approval/i);
  assert.ok(!admin.includes("super-secret-ms-value-never-leak"));

  const tenant = microsoftOAuthError("access_denied", "AADSTS50020: User account from identity provider does not exist in tenant");
  assert.match(tenant, /not permitted by the configured tenant/i);

  const ca = microsoftOAuthError("interaction_required", "AADSTS53003: Access has been blocked by Conditional Access policies");
  assert.match(ca, /Conditional Access/i);

  const cancelled = microsoftOAuthError("access_denied", "User cancelled", "cancel");
  assert.match(cancelled, /cancelled/i);

  const revoked = microsoftOAuthError("invalid_grant", "AADSTS700082: The refresh token has expired");
  assert.match(revoked, /expired or access was revoked/i);
});

test("Microsoft OAuth sign-in, encrypted token storage, cancellation, tenant error, and reconnect", async () => {
  let lastTokenBody = "";
  microsoftApi.fetch = async (url, init) => {
    if (url.includes("/oauth2/v2.0/token")) {
      lastTokenBody = String(init?.body || "");
      return jsonResponse({
        access_token: "ms-access-token-initial-secret",
        refresh_token: "ms-refresh-token-initial-secret",
        expires_in: 3600,
        scope: "offline_access openid User.Read Mail.ReadWrite Mail.Send",
      });
    }
    if (url.startsWith("https://graph.microsoft.com/v1.0/me?")) {
      return jsonResponse({ mail: "alex@outlook.test", userPrincipalName: "alex@outlook.test" });
    }
    // Sync requests triggered after connect return empty inbox.
    if (url.includes("/mailFolders/inbox/messages")) {
      return jsonResponse({ value: [] });
    }
    return jsonResponse({}, 404);
  };

  // 1. Start OAuth flow
  const startRes = await fetch(`${baseUrl}/api/oauth/microsoft/start`, {
    method: "POST",
    headers: headers(),
    body: JSON.stringify({}),
  });
  assert.equal(startRes.status, 200);
  const { url: launchPath } = (await startRes.json()) as { url: string };
  assert.ok(launchPath.startsWith("/api/oauth/microsoft?launch="));

  // 2. Follow launch URL (no auto redirect)
  const authRes = await fetch(`${baseUrl}${launchPath}`, { redirect: "manual" });
  assert.equal(authRes.status, 302);
  const location = authRes.headers.get("location")!;
  const authUrl = new URL(location);
  assert.equal(authUrl.origin, "https://login.microsoftonline.com");
  assert.equal(authUrl.pathname, "/common/oauth2/v2.0/authorize");
  assert.equal(authUrl.searchParams.get("code_challenge_method"), "S256");
  assert.ok(authUrl.searchParams.get("code_challenge"));
  const state = authUrl.searchParams.get("state")!;
  const cookieHeader = authRes.headers.get("set-cookie")!;
  assert.match(cookieHeader, /microsoft_oauth_state=/);
  const stateCookie = cookieHeader.split(";")[0];

  // 3. Callback with valid code and state
  const cbRes = await fetch(
    `${baseUrl}/api/oauth/microsoft/callback?code=auth-code-123&state=${encodeURIComponent(state)}`,
    { headers: { Cookie: stateCookie } },
  );
  assert.equal(cbRes.status, 200);
  assert.match(await cbRes.text(), /Account connected/i);
  assert.match(lastTokenBody, /code_verifier=/);
  assert.match(lastTokenBody, /grant_type=authorization_code/);

  const saved = all("account").find((a) => a.provider === "microsoft" && a.email === "alex@outlook.test");
  assert.ok(saved);
  assert.equal(saved.credentials.refreshToken, "ms-refresh-token-initial-secret");
  assert.equal(saved.credentials.accessToken, "ms-access-token-initial-secret");
  assert.equal(saved.credentials.tenantId, "common");

  // Verify encrypted storage on disk does not contain plaintext tokens
  const files = readdirSync(dir);
  assert.ok(files.length > 0);
  for (const file of files) {
    const bytes = readFileSync(path.join(dir, file));
    assert.equal(bytes.includes(Buffer.from("ms-refresh-token-initial-secret")), false);
    assert.equal(bytes.includes(Buffer.from("ms-access-token-initial-secret")), false);
  }

  // 4. Invalid / replayed state is rejected
  const replayRes = await fetch(
    `${baseUrl}/api/oauth/microsoft/callback?code=auth-code-123&state=${encodeURIComponent(state)}`,
    { headers: { Cookie: stateCookie } },
  );
  assert.equal(replayRes.status, 400);
  assert.match(await replayRes.text(), /Invalid or expired sign-in/i);

  // 5. Cancellation outcome
  const startCancel = await fetch(`${baseUrl}/api/oauth/microsoft/start`, {
    method: "POST",
    headers: headers(),
    body: JSON.stringify({}),
  });
  const cancelLaunch = ((await startCancel.json()) as { url: string }).url;
  const cancelAuth = await fetch(`${baseUrl}${cancelLaunch}`, { redirect: "manual" });
  const cancelState = new URL(cancelAuth.headers.get("location")!).searchParams.get("state")!;
  const cancelCookie = cancelAuth.headers.get("set-cookie")!.split(";")[0];
  const cancelCb = await fetch(
    `${baseUrl}/api/oauth/microsoft/callback?error=access_denied&error_subcode=cancel&state=${encodeURIComponent(cancelState)}`,
    { headers: { Cookie: cancelCookie } },
  );
  assert.equal(cancelCb.status, 400);
  assert.match(await cancelCb.text(), /cancelled/i);

  // 6. Tenant / admin consent restriction outcome (no secret leakage)
  const startConsent = await fetch(`${baseUrl}/api/oauth/microsoft/start`, {
    method: "POST",
    headers: headers(),
    body: JSON.stringify({}),
  });
  const consentLaunch = ((await startConsent.json()) as { url: string }).url;
  const consentAuth = await fetch(`${baseUrl}${consentLaunch}`, { redirect: "manual" });
  const consentState = new URL(consentAuth.headers.get("location")!).searchParams.get("state")!;
  const consentCookie = consentAuth.headers.get("set-cookie")!.split(";")[0];
  const consentCb = await fetch(
    `${baseUrl}/api/oauth/microsoft/callback?error=interaction_required&error_description=${encodeURIComponent("AADSTS90094: Admin approval needed")}&state=${encodeURIComponent(consentState)}`,
    { headers: { Cookie: consentCookie } },
  );
  assert.equal(consentCb.status, 400);
  const consentBody = await consentCb.text();
  assert.match(consentBody, /administrator approval/i);
  assert.ok(!consentBody.includes(process.env.MICROSOFT_CLIENT_SECRET!));

  // 7. Reconnect with wrong email fails; reconnect with matching email updates tokens and clears error
  put("account", saved.id, { ...saved, error: "Token revoked" });
  const startWrong = await fetch(`${baseUrl}/api/oauth/microsoft/start`, {
    method: "POST",
    headers: headers(),
    body: JSON.stringify({ accountId: saved.id }),
  });
  const wrongLaunch = ((await startWrong.json()) as { url: string }).url;
  const wrongAuth = await fetch(`${baseUrl}${wrongLaunch}`, { redirect: "manual" });
  const wrongState = new URL(wrongAuth.headers.get("location")!).searchParams.get("state")!;
  const wrongCookie = wrongAuth.headers.get("set-cookie")!.split(";")[0];
  microsoftApi.fetch = async (url) => {
    if (url.includes("/oauth2/v2.0/token")) {
      return jsonResponse({ access_token: "other-access", refresh_token: "other-refresh", expires_in: 3600 });
    }
    if (url.startsWith("https://graph.microsoft.com/v1.0/me?")) {
      return jsonResponse({ mail: "someone-else@outlook.test" });
    }
    return jsonResponse({ value: [] });
  };
  const wrongCb = await fetch(
    `${baseUrl}/api/oauth/microsoft/callback?code=wrong&state=${encodeURIComponent(wrongState)}`,
    { headers: { Cookie: wrongCookie } },
  );
  assert.equal(wrongCb.status, 400);
  assert.match(await wrongCb.text(), /Microsoft account you chose/i);
  assert.equal(get("account", saved.id)?.credentials.refreshToken, "ms-refresh-token-initial-secret");

  // Matching reconnect
  const startGood = await fetch(`${baseUrl}/api/oauth/microsoft/start`, {
    method: "POST",
    headers: headers(),
    body: JSON.stringify({ accountId: saved.id }),
  });
  const goodLaunch = ((await startGood.json()) as { url: string }).url;
  const goodAuth = await fetch(`${baseUrl}${goodLaunch}`, { redirect: "manual" });
  const goodState = new URL(goodAuth.headers.get("location")!).searchParams.get("state")!;
  const goodCookie = goodAuth.headers.get("set-cookie")!.split(";")[0];
  microsoftApi.fetch = async (url) => {
    if (url.includes("/oauth2/v2.0/token")) {
      return jsonResponse({ access_token: "ms-access-reconnected", refresh_token: "ms-refresh-reconnected", expires_in: 3600 });
    }
    if (url.startsWith("https://graph.microsoft.com/v1.0/me?")) {
      return jsonResponse({ mail: "alex@outlook.test" });
    }
    return jsonResponse({ value: [] });
  };
  const goodCb = await fetch(
    `${baseUrl}/api/oauth/microsoft/callback?code=good&state=${encodeURIComponent(goodState)}`,
    { headers: { Cookie: goodCookie } },
  );
  assert.equal(goodCb.status, 200);
  const updated = get("account", saved.id)!;
  assert.equal(updated.credentials.refreshToken, "ms-refresh-reconnected");
  assert.equal(updated.error, undefined);

  remove("account", saved.id);
});

test("Microsoft sync supports pagination, partial failures, token refresh/rotation, and revocation", async () => {
  const account: StoredAccount = {
    id: "ms-acc-sync",
    email: "sync@contoso.test",
    provider: "microsoft",
    credentials: {
      refreshToken: "refresh-v1",
      accessToken: "expired-access",
      accessTokenExpiresAt: Date.now() - 10_000,
      tenantId: "organizations",
    },
  };
  put("account", account.id, account);

  // 1. Expired access token triggers refresh + rotation, then paginates 2 pages
  let refreshCalls = 0;
  microsoftApi.fetch = async (url, init) => {
    if (url.includes("/organizations/oauth2/v2.0/token")) {
      refreshCalls++;
      return jsonResponse({ access_token: "fresh-access-v2", refresh_token: "refresh-v2", expires_in: 3600 });
    }
    assert.equal((init?.headers as Record<string, string>)?.Authorization, "Bearer fresh-access-v2");
    if (url.includes("/mailFolders/inbox/messages") && !url.includes("page=2")) {
      return jsonResponse({
        value: [{ id: "m1", conversationId: "c1", isRead: false, receivedDateTime: "2026-01-01T10:00:00Z" }],
        "@odata.nextLink": "https://graph.microsoft.com/v1.0/me/mailFolders/inbox/messages?page=2",
      });
    }
    if (url === "https://graph.microsoft.com/v1.0/me/mailFolders/inbox/messages?page=2") {
      return jsonResponse({
        value: [{ id: "m2", conversationId: "c2", isRead: true, receivedDateTime: "2026-01-01T11:00:00Z" }],
      });
    }
    if (url.endsWith("/messages/m1/$value")) {
      return new Response(rawMime("sender1@example.test", account.email, "Page 1", "Body 1", "m1"), { status: 200 });
    }
    if (url.endsWith("/messages/m2/$value")) {
      return new Response(rawMime("sender2@example.test", account.email, "Page 2", "Body 2", "m2"), { status: 200 });
    }
    return jsonResponse({}, 404);
  };

  const batches: unknown[][] = [];
  const listed = await providers.microsoft.list(account, new Map(), (batch) => batches.push(batch));
  assert.equal(refreshCalls, 1);
  assert.equal(listed.length, 2);
  assert.deepEqual(listed.map((m) => [m.remoteId, m.unread, m.subject]), [
    ["m1", true, "Page 1"],
    ["m2", false, "Page 2"],
  ]);
  assert.equal(get("account", account.id)?.credentials.refreshToken, "refresh-v2");
  assert.equal(batches.length, 2);

  // 2. Partial failure: first item in batch succeeds and is delivered via onBatch before second item fails
  const delivered: string[] = [];
  microsoftApi.fetch = async (url) => {
    if (url.includes("/mailFolders/inbox/messages")) {
      return jsonResponse({
        value: [
          { id: "ok1", isRead: false, receivedDateTime: "2026-01-02T10:00:00Z" },
          { id: "bad2", isRead: false, receivedDateTime: "2026-01-02T11:00:00Z" },
        ],
      });
    }
    if (url.endsWith("/messages/ok1/$value")) {
      return new Response(rawMime("good@example.test", account.email, "OK", "Good body", "ok1"), { status: 200 });
    }
    if (url.endsWith("/messages/bad2/$value")) {
      return jsonResponse({ error: { code: "ErrorInternalServerError", message: "transient" } }, 503);
    }
    return jsonResponse({}, 404);
  };
  await assert.rejects(
    () => providers.microsoft.list(account, new Map(), (batch) => {
      for (const item of batch) delivered.push(item.id);
    }),
    (error: unknown) => error instanceof SyncError && error.failure.kind === "transient",
  );
  assert.deepEqual(delivered, [`${account.id}:ok1`]);

  // 3. Untrusted @odata.nextLink is rejected
  microsoftApi.fetch = async () => jsonResponse({
    value: [],
    "@odata.nextLink": "https://evil.example.test/v1.0/me/messages",
  });
  await assert.rejects(
    () => providers.microsoft.list(account, new Map()),
    (error: unknown) => error instanceof SyncError && error.failure.code === "INCOMPLETE_LIST",
  );

  // 4. Revoked refresh token surfaces clear auth SyncError
  put("account", account.id, {
    ...get("account", account.id)!,
    credentials: { refreshToken: "revoked-token", tenantId: "organizations" },
  });
  microsoftApi.fetch = async (url) => {
    if (url.includes("/oauth2/v2.0/token")) {
      return jsonResponse({ error: "invalid_grant", error_description: "AADSTS700082: revoked" }, 400);
    }
    return jsonResponse({}, 401);
  };
  await assert.rejects(
    () => providers.microsoft.list(get("account", account.id)!, new Map()),
    (error: unknown) => error instanceof SyncError && error.failure.kind === "auth" && error.failure.code === "invalid_grant" && /Reconnect with Microsoft/i.test(error.message),
  );

  // 5. Consent-required refresh response also maps to auth SyncError so Settings offers reconnect
  microsoftApi.fetch = async (url) => {
    if (url.includes("/oauth2/v2.0/token")) {
      return jsonResponse({ error: "consent_required", error_description: "AADSTS65001: user or admin has not consented" }, 400);
    }
    return jsonResponse({}, 401);
  };
  await assert.rejects(
    () => providers.microsoft.list(get("account", account.id)!, new Map()),
    (error: unknown) => error instanceof SyncError && error.failure.kind === "auth" && error.failure.code === "invalid_grant" && /Reconnect with Microsoft/i.test(error.message),
  );

  remove("account", account.id);
});

test("Microsoft read state, archive, inbox, trash, batch flags, and account isolation", async () => {
  const accA: StoredAccount = {
    id: "ms-acc-a",
    email: "a@contoso.test",
    provider: "microsoft",
    credentials: { refreshToken: "ref-a", accessToken: "token-a", accessTokenExpiresAt: Date.now() + 3600_000, tenantId: "common" },
  };
  const accB: StoredAccount = {
    id: "ms-acc-b",
    email: "b@contoso.test",
    provider: "microsoft",
    credentials: { refreshToken: "ref-b", accessToken: "token-b", accessTokenExpiresAt: Date.now() + 3600_000, tenantId: "common" },
  };
  put("account", accA.id, accA);
  put("account", accB.id, accB);

  const calls: { url: string; method: string; auth: string; body?: string }[] = [];
  microsoftApi.fetch = async (url, init) => {
    const auth = (init?.headers as Record<string, string>)?.Authorization || "";
    calls.push({ url, method: init?.method || "GET", auth, body: typeof init?.body === "string" ? init.body : undefined });
    if (url.endsWith("/move")) {
      const dest = typeof init?.body === "string" ? (JSON.parse(init.body) as { destinationId?: string }).destinationId : "";
      return jsonResponse({ id: dest === "inbox" ? "restored-inbox-id" : "moved-new-id" });
    }
    if (url.endsWith("/$batch")) {
      return jsonResponse({
        responses: [
          { id: "0", status: 200 },
          { id: "1", status: 429 },
        ],
      });
    }
    return new Response(null, { status: 200 });
  };

  const mailA = { id: "ms-acc-a:msg-1", accountId: accA.id, remoteId: "msg-1", unread: true } as Mail;
  const mailA2 = { id: "ms-acc-a:msg-2", accountId: accA.id, remoteId: "msg-2", unread: true } as Mail;

  await providers.microsoft.update(accA, mailA, "read");
  const archived = await providers.microsoft.update(accA, mailA, "archive");
  assert.deepEqual(archived, { remoteId: "moved-new-id" });
  const restored = await providers.microsoft.update(accA, { ...mailA, remoteId: "moved-new-id" }, "inbox");
  assert.deepEqual(restored, { remoteId: "restored-inbox-id" });
  await providers.microsoft.update(accA, mailA, "trash");
  const untouched = await providers.microsoft.updateFlags(accA, [mailA, mailA2], "read");
  assert.deepEqual(untouched, [mailA2.id]);

  // Every call used strictly accA's Bearer token, never accB's
  assert.ok(calls.length === 5);
  assert.ok(calls.every((c) => c.auth === "Bearer token-a"));
  assert.equal(JSON.parse(calls[0].body!).isRead, true);
  assert.equal(JSON.parse(calls[1].body!).destinationId, "archive");
  assert.equal(JSON.parse(calls[2].body!).destinationId, "inbox");
  assert.equal(JSON.parse(calls[3].body!).destinationId, "deleteditems");

  remove("account", accA.id);
  remove("account", accB.id);
});

test("Microsoft send retains duplicate-protection behavior via Outbox", async () => {
  const acc: StoredAccount = {
    id: "ms-acc-send",
    email: "sender@contoso.test",
    provider: "microsoft",
    credentials: { refreshToken: "ref-send", accessToken: "token-send", accessTokenExpiresAt: Date.now() + 3600_000, tenantId: "common" },
  };
  put("account", acc.id, acc);

  let sendAttempts = 0;
  microsoftApi.fetch = async (url, init) => {
    if (url.endsWith("/v1.0/me/sendMail")) {
      sendAttempts++;
      assert.equal(init?.method, "POST");
      assert.equal((init?.headers as Record<string, string>)?.["Content-Type"], "text/plain");
      assert.equal((init?.headers as Record<string, string>)?.Authorization, "Bearer token-send");
      // First attempt fails ambiguously after submission (500) -> must become uncertain, not auto-retried!
      if (sendAttempts === 1) {
        return jsonResponse({ error: { code: "ErrorInternalServerError", message: "server error" } }, 500);
      }
      return new Response(null, { status: 202 });
    }
    return jsonResponse({}, 404);
  };

  const outbox = new Outbox(() => {});
  const draft1 = randomUUID();
  const payload1 = {
    accountId: acc.id,
    to: ["recipient@example.test"],
    subject: "Quarterly Update",
    body: "Hello from Microsoft 365",
  };
  put("draft", draft1, {
    id: draft1,
    revision: 1,
    updatedAt: Date.now(),
    sendUnknown: false,
    ...payload1,
  });
  const entry = outbox.enqueue({ sourceDraftId: draft1, sourceRevision: 1, payload: payload1 });
  await outbox.submit(entry.id);
  const afterAmbiguous = get("outbox", entry.id)!;
  assert.equal(afterAmbiguous.state, "unknown");
  assert.equal(sendAttempts, 1);

  // Attempting to submit an unknown entry again is rejected (duplicate protection)
  await assert.rejects(() => outbox.submit(entry.id), /Only pending mail can be sent/i);
  assert.equal(sendAttempts, 1);

  // A pre-acceptance 400 error marks failed (safe to retry, not unknown)
  microsoftApi.fetch = async () => {
    sendAttempts++;
    throw new MicrosoftApiError("Bad request", { status: 400, code: "ErrorInvalidRecipients" });
  };
  const draft2 = randomUUID();
  const payload2 = {
    accountId: acc.id,
    to: ["bad@example.test"],
    subject: "Invalid",
    body: "Test",
  };
  put("draft", draft2, {
    id: draft2,
    revision: 1,
    updatedAt: Date.now(),
    sendUnknown: false,
    ...payload2,
  });
  const entry2 = outbox.enqueue({ sourceDraftId: draft2, sourceRevision: 1, payload: payload2 });
  await outbox.submit(entry2.id);
  assert.equal(get("outbox", entry2.id)?.state, "failed");

  remove("outbox", entry.id);
  remove("outbox", entry2.id);
  remove("draft", draft1);
  remove("draft", draft2);
  remove("account", acc.id);
});

test("Microsoft Fetch Sent and search fall back to Graph metadata when a message exceeds rawMailLimit", async () => {
  const acc: StoredAccount = {
    id: `ms-oversized-${randomUUID().slice(0, 6)}`,
    email: "oversized@contoso.test",
    provider: "microsoft",
    credentials: { refreshToken: "ref-oversized", accessToken: "token-oversized", accessTokenExpiresAt: Date.now() + 3600_000, tenantId: "common" },
  };
  put("account", acc.id, acc);
  const { rawMailLimit } = await import("./mime-limits.js");

  microsoftApi.fetch = async (url) => {
    if (url.includes("/me/mailFolders/sentitems/messages")) {
      return jsonResponse({
        value: [{
          id: "sent-big-1",
          conversationId: "conv-big-sent",
          isRead: true,
          receivedDateTime: "2026-12-06T12:00:00Z",
          internetMessageId: "<sent-big-1@contoso.test>",
          from: { emailAddress: { name: "Sender", address: "oversized@contoso.test" } },
          toRecipients: [{ emailAddress: { name: "Recipient", address: "recip@example.test" } }],
          subject: "Huge Sent Deck",
          hasAttachments: true,
        }],
      });
    }
    if (url.includes("/me/mailFolders/inbox?$select=id")) return jsonResponse({ id: "folder-inbox" });
    if (url.includes("/me/mailFolders/sentitems?$select=id")) return jsonResponse({ id: "folder-sent" });
    if (url.includes("/me/messages?")) {
      return jsonResponse({
        value: [{
          id: "search-big-1",
          conversationId: "conv-big-search",
          isRead: false,
          receivedDateTime: "2026-12-05T10:00:00Z",
          parentFolderId: "folder-inbox",
          internetMessageId: "<search-big-1@example.test>",
          from: { emailAddress: { name: "Partner", address: "partner@example.test" } },
          toRecipients: [{ emailAddress: { address: "oversized@contoso.test" } }],
          subject: "Huge Search Attachment",
          hasAttachments: true,
        }],
      });
    }
    if (url.endsWith("/$value")) {
      return new Response("", { status: 200, headers: { "content-length": String(rawMailLimit + 1024) } });
    }
    if (url.includes("/attachments?")) {
      return jsonResponse({
        value: [{ id: "att-big", name: "deck.pdf", contentType: "application/pdf", size: 30_000_000, isInline: false }],
      });
    }
    return jsonResponse({}, 404);
  };

  try {
    const sent = await providers.microsoft.sent(acc, 10);
    assert.equal(sent.messages.length, 1);
    assert.equal(sent.messages[0].subject, "Huge Sent Deck");
    assert.equal(sent.messages[0].direction, "sent");
    assert.equal(sent.messages[0].unread, false);
    assert.deepEqual(sent.messages[0].labelIds, ["SENT"]);
    assert.deepEqual(sent.messages[0].attachments?.map((att) => att.filename), ["deck.pdf"]);

    const { providerSearchPlan } = await import("../shared/mail-search.js");
    const plan = providerSearchPlan("deck");
    assert.ok(!("error" in plan));
    const found = await providers.microsoft.search(acc, plan, {
      limit: 10,
      signal: new AbortController().signal,
      known: () => false,
    });
    assert.equal(found.messages.length, 1);
    assert.equal(found.messages[0].subject, "Huge Search Attachment");
    assert.equal(found.messages[0].direction, "received");
    assert.equal(found.messages[0].unread, true);
    assert.deepEqual(found.messages[0].labelIds, ["INBOX"]);
    assert.deepEqual(found.messages[0].attachments?.map((att) => att.filename), ["deck.pdf"]);
  } finally {
    remove("account", acc.id);
  }
});

test("Microsoft replies to new outbox mail clear reminders before the Sent copy is cached", async t => {
  for (const withAttachment of [false, true]) await t.test(withAttachment ? "referenced attachment" : "no attachments", async t => {
    const now = Date.now();
    const acc: StoredAccount = {
      id: "ms-acc-reminder", email: "sender@contoso.test", provider: "microsoft",
      credentials: { accessToken: "token-reminder", accessTokenExpiresAt: now + 3600_000, tenantId: "common" },
    };
    const previousFetch = microsoftApi.fetch;
    const draftId = randomUUID();
    const replyId = `${acc.id}:reply`;
    put("account", acc.id, acc);
    t.after(() => {
      microsoftApi.fetch = previousFetch;
      remove("mail", replyId);
      remove("draft", draftId);
      remove("account", acc.id);
    });
    const recipient = "recipient@example.test";
    const payload = {
      accountId: acc.id, to: [recipient], subject: "New conversation", body: "Synthetic message",
      ...(withAttachment ? { attachments: [await storeAttachmentBytes(acc.id, "note.txt", "text/plain",
        Readable.from([Buffer.from("Synthetic attachment")]), new AbortController().signal)] } : {}),
    };
    let sentMessageId: string | undefined;
    const draftMessageId = "<graph-draft@example.test>";
    const graphDraftPath = "/v1.0/me/messages/immutable%2Fgraph";
    let submissions = 0;
    const replyDate = now + 10_000;
    microsoftApi.fetch = async (url, init) => {
      if (url.endsWith("/v1.0/me/sendMail")) {
        submissions++;
        const mime = Buffer.from(String(init?.body), "base64").toString("utf8");
        sentMessageId = /^Message-ID: (<[^>]+>)\r?$/im.exec(mime)?.[1];
        return new Response(null, { status: 202 });
      }
      if (url.endsWith("/v1.0/me/messages") || url.includes(graphDraftPath)) {
        assert.equal((init?.headers as Record<string, string>)?.Prefer, 'IdType="ImmutableId"');
        if (url.endsWith("/v1.0/me/messages")) {
          assert.equal(init?.method, "POST");
          const mime = Buffer.from(String(init?.body), "base64").toString("utf8");
          assert.match(mime, /Subject: New conversation/);
          assert.equal(mime.includes('filename=note.txt'), withAttachment);
          return jsonResponse({ id: "immutable/graph", internetMessageId: draftMessageId }, 201);
        }
        if (url.endsWith(`${graphDraftPath}/send`)) {
          assert.equal(init?.method, "POST");
          submissions++;
          sentMessageId = withAttachment ? draftMessageId : "<graph-sent@example.test>";
          return new Response(null, { status: 202 });
        }
        assert.equal(init?.method, "GET");
        assert.equal(submissions, 1);
        return withAttachment ? jsonResponse({}, 404) : jsonResponse({ isDraft: false, internetMessageId: sentMessageId });
      }
      if (url.includes("/mailFolders/inbox/messages")) return jsonResponse({ value: [{
        id: "reply", conversationId: "new-graph-conversation", receivedDateTime: new Date(replyDate).toISOString(),
      }] });
      if (url.endsWith("/messages/reply/$value")) return new Response(
        `In-Reply-To: ${sentMessageId}\r\n` + rawMime(recipient, acc.email, "Re: New conversation", "Synthetic reply", "ms-reply")
          .replace(/^Date: .*$/m, `Date: ${new Date(replyDate).toUTCString()}`),
      );
      return jsonResponse({}, 404);
    };
    put("draft", draftId, { ...payload, id: draftId, revision: 1, updatedAt: now, sendUnknown: false, replyReminderAt: now + 60_000 });
    const box = new Outbox(() => {}, () => now);
    const entry = box.enqueue({ sourceDraftId: draftId, sourceRevision: 1, payload });
    t.after(() => { remove("outbox", entry.id); remove("replyReminder", entry.id); });
    await box.submit(entry.id);
    assert.equal(get("outbox", entry.id)?.state, "sent");
    assert.equal(submissions, 1);
    assert.ok(sentMessageId);
    const [reply] = await providers.microsoft.list(acc, new Map());
    assert.equal(reply.inReplyTo, sentMessageId);
    put("mail", reply.id, { ...reply, category: "important", relevance: 2, reason: "", archived: false, snoozedUntil: null });
    assert.equal((await replyReminders()).find(item => item.id === entry.id)?.reply?.id, replyId);
  });
});

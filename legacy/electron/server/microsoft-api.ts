import { createHash, randomBytes } from "node:crypto";
import type { StoredAccount } from "./store.js";

export const MICROSOFT_SCOPES = [
  "offline_access",
  "openid",
  "User.Read",
  "Mail.ReadWrite",
  "Mail.Send",
] as const;

export const MICROSOFT_LOGIN_ORIGIN = "https://login.microsoftonline.com";
export const MICROSOFT_GRAPH_ORIGIN = "https://graph.microsoft.com";

export type MicrosoftTokenResponse = {
  accessToken: string;
  refreshToken?: string;
  expiresAt: number;
  scope?: string;
};

export class MicrosoftApiError extends Error {
  readonly status?: number;
  readonly code: string;
  readonly response: { status?: number; data?: { error?: string | { code?: string; message?: string } } };

  constructor(
    message: string,
    options: { status?: number; code?: string; detail?: string | { code?: string; message?: string } } = {},
  ) {
    super(message);
    this.name = "MicrosoftApiError";
    this.status = options.status;
    this.code = options.code || "UNKNOWN";
    this.response = {
      ...(options.status !== undefined ? { status: options.status } : {}),
      ...(options.detail !== undefined ? { data: { error: options.detail } } : {}),
    };
  }
}

// Testable HTTP facade, matching server/google-api.ts.
export const microsoftApi = {
  fetch: (url: string, init?: RequestInit) => globalThis.fetch(url, init),
};

export function microsoftTenant(tenantId?: string): string {
  const raw = (tenantId ?? process.env.MICROSOFT_TENANT_ID ?? "").trim() || "common";
  if (raw.length > 128 || raw.includes("..") || raw.startsWith(".") || raw.endsWith(".") || !/^[a-zA-Z0-9.-]+$/.test(raw))
    throw new Error("Microsoft tenant ID must be a tenant GUID, domain name, or common, consumers, or organizations.");
  return raw;
}

export function createPkce(): { verifier: string; challenge: string } {
  const verifier = randomBytes(32).toString("base64url");
  const challenge = createHash("sha256").update(verifier).digest("base64url");
  return { verifier, challenge };
}

export function microsoftRedirectUri(origin?: string): string {
  return `${origin || process.env.APP_URL || "http://127.0.0.1:5173"}/api/oauth/microsoft/callback`;
}

export function microsoftAuthUrl(options: {
  origin?: string;
  state: string;
  codeChallenge: string;
  loginHint?: string;
  tenantId?: string;
  prompt?: "select_account" | "consent";
}): string {
  const clientId = process.env.MICROSOFT_CLIENT_ID;
  if (!clientId) throw new Error("Save your Microsoft client ID in Emc² Settings, then try again.");
  const tenant = microsoftTenant(options.tenantId);
  const params = new URLSearchParams({
    client_id: clientId,
    response_type: "code",
    redirect_uri: microsoftRedirectUri(options.origin),
    response_mode: "query",
    scope: MICROSOFT_SCOPES.join(" "),
    state: options.state,
    code_challenge: options.codeChallenge,
    code_challenge_method: "S256",
    prompt: options.prompt || "select_account",
  });
  if (options.loginHint) params.set("login_hint", options.loginHint);
  return `${MICROSOFT_LOGIN_ORIGIN}/${encodeURIComponent(tenant)}/oauth2/v2.0/authorize?${params}`;
}

// Maps Microsoft identity platform OAuth/AADSTS errors to safe, actionable copy
// without echoing tokens, secrets, or tenant internals.
export function microsoftOAuthError(error: unknown, description?: unknown, subcode?: unknown): string {
  const code = typeof error === "string" ? error.toLowerCase() : "";
  const desc = typeof description === "string" ? description : "";
  const sub = typeof subcode === "string" ? subcode.toLowerCase() : "";
  const combined = `${code} ${sub} ${desc}`.toLowerCase();

  if (
    combined.includes("aadsts90094") ||
    combined.includes("admin_consent") ||
    combined.includes("consent_required") ||
    combined.includes("need admin approval") ||
    combined.includes("administrator") && combined.includes("consent")
  )
    return "Your organization requires administrator approval before Emc² can access Microsoft mail. Ask your Microsoft 365 administrator to approve this app, then try again.";

  if (
    combined.includes("aadsts53003") ||
    combined.includes("aadsts53000") ||
    combined.includes("conditional access")
  )
    return "Your organization's Conditional Access policy blocked Microsoft sign-in. Contact your Microsoft 365 administrator.";

  if (
    combined.includes("aadsts50020") ||
    combined.includes("aadsts500200") ||
    combined.includes("not found in the directory")
  )
    return "This Microsoft account is not permitted by the configured tenant. Check the Microsoft tenant setting in Emc² Settings or sign in with an account from that organization.";

  if (
    combined.includes("aadsts700016") ||
    combined.includes("aadsts7000218") ||
    combined.includes("aadsts50011") ||
    code === "unauthorized_client" ||
    code === "invalid_client"
  )
    return "Microsoft sign-in setup does not match your Entra ID app registration. Check the client ID, tenant, redirect URI, and client secret in Emc² Settings.";

  if (
    code === "invalid_grant" ||
    combined.includes("aadsts65001") ||
    combined.includes("aadsts700082") ||
    combined.includes("aadsts50173") ||
    combined.includes("aadsts50076") ||
    code === "interaction_required"
  )
    return "Microsoft sign-in expired or access was revoked. Reconnect with Microsoft in Emc² Settings.";

  if (code === "access_denied" || sub === "cancel")
    return "Microsoft sign-in was cancelled.";

  return "Microsoft connection failed. Reconnect and try again.";
}

export function isSafeGraphNextLink(url: string): boolean {
  try {
    const parsed = new URL(url);
    return parsed.origin === MICROSOFT_GRAPH_ORIGIN && parsed.pathname.startsWith("/v1.0/");
  } catch {
    return false;
  }
}

function combineSignals(timeout: number, signal?: AbortSignal): AbortSignal {
  const timer = AbortSignal.timeout(timeout);
  return signal ? AbortSignal.any([signal, timer]) : timer;
}

async function readBoundedBytes(response: Response, maxBytes: number): Promise<Buffer> {
  const declared = Number(response.headers.get("content-length"));
  if (Number.isFinite(declared) && declared > maxBytes)
    throw new Error(`Microsoft response exceeded the ${maxBytes} byte limit.`);
  if (!response.body) return Buffer.alloc(0);
  const chunks: Buffer[] = [];
  let total = 0;
  const reader = response.body.getReader();
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      const buf = Buffer.from(value.buffer, value.byteOffset, value.byteLength);
      total += buf.length;
      if (total > maxBytes) {
        await reader.cancel().catch(() => {});
        throw new Error(`Microsoft response exceeded the ${maxBytes} byte limit.`);
      }
      chunks.push(buf);
    }
  } finally {
    reader.releaseLock();
  }
  return Buffer.concat(chunks, total);
}

async function tokenRequest(body: URLSearchParams, tenantId?: string, signal?: AbortSignal): Promise<MicrosoftTokenResponse> {
  const clientId = process.env.MICROSOFT_CLIENT_ID;
  if (!clientId) throw new MicrosoftApiError("Save your Microsoft client ID in Emc² Settings, then try again.", { status: 400, code: "AUTH_REJECTED" });
  const tenant = microsoftTenant(tenantId);
  body.set("client_id", clientId);
  if (process.env.MICROSOFT_CLIENT_SECRET) body.set("client_secret", process.env.MICROSOFT_CLIENT_SECRET);

  const response = await microsoftApi.fetch(
    `${MICROSOFT_LOGIN_ORIGIN}/${encodeURIComponent(tenant)}/oauth2/v2.0/token`,
    {
      method: "POST",
      headers: { "Content-Type": "application/x-www-form-urlencoded" },
      body: body.toString(),
      redirect: "error",
      signal: combineSignals(30000, signal),
    },
  );
  const raw = (await readBoundedBytes(response, 256 * 1024)).toString("utf8");
  let data: Record<string, unknown> = {};
  try { data = raw ? JSON.parse(raw) as Record<string, unknown> : {}; } catch { /* non-JSON body */ }
  if (!response.ok) {
    const oauthCode = typeof data.error === "string" ? data.error : undefined;
    const message = microsoftOAuthError(oauthCode, data.error_description, data.suberror);
    const normalizedCode =
      oauthCode === "invalid_grant" ||
      oauthCode === "interaction_required" ||
      oauthCode === "consent_required" ||
      oauthCode === "login_required" ||
      oauthCode === "invalid_token"
        ? "invalid_grant"
        : response.status === 401 ? "AUTH_REJECTED" : oauthCode || "HTTP_ERROR";
    throw new MicrosoftApiError(message, {
      status: response.status,
      code: normalizedCode,
      detail: normalizedCode,
    });
  }
  const accessToken = typeof data.access_token === "string" ? data.access_token : "";
  if (!accessToken) throw new MicrosoftApiError("Microsoft did not return an access token.", { status: 502, code: "AUTH_REJECTED" });
  const expiresIn = typeof data.expires_in === "number" && Number.isFinite(data.expires_in) ? data.expires_in : 3600;
  return {
    accessToken,
    refreshToken: typeof data.refresh_token === "string" && data.refresh_token ? data.refresh_token : undefined,
    expiresAt: Date.now() + Math.max(60, expiresIn) * 1000,
    scope: typeof data.scope === "string" ? data.scope : undefined,
  };
}

export function exchangeMicrosoftCode(options: {
  code: string;
  codeVerifier: string;
  origin?: string;
  tenantId?: string;
  signal?: AbortSignal;
}): Promise<MicrosoftTokenResponse> {
  const body = new URLSearchParams({
    grant_type: "authorization_code",
    code: options.code,
    redirect_uri: microsoftRedirectUri(options.origin),
    code_verifier: options.codeVerifier,
    scope: MICROSOFT_SCOPES.join(" "),
  });
  return tokenRequest(body, options.tenantId, options.signal);
}

export function refreshMicrosoftToken(options: {
  refreshToken: string;
  tenantId?: string;
  signal?: AbortSignal;
}): Promise<MicrosoftTokenResponse> {
  const body = new URLSearchParams({
    grant_type: "refresh_token",
    refresh_token: options.refreshToken,
    scope: MICROSOFT_SCOPES.join(" "),
  });
  return tokenRequest(body, options.tenantId, options.signal);
}

const pendingRefreshes = new Map<string, Promise<string>>();

export async function ensureMicrosoftAccessToken(
  a: StoredAccount,
  options: { forceRefresh?: boolean; signal?: AbortSignal } = {},
): Promise<string> {
  const { get, put } = await import("./store.js");
  const latest = get("account", a.id);
  const current = latest && latest.provider === "microsoft" ? latest : a;
  if (
    !options.forceRefresh &&
    current.credentials.accessToken &&
    typeof current.credentials.accessTokenExpiresAt === "number" &&
    current.credentials.accessTokenExpiresAt > Date.now() + 60_000
  ) {
    return current.credentials.accessToken;
  }
  const existing = pendingRefreshes.get(a.id);
  if (existing && !options.forceRefresh) return existing;

  const refreshToken = current.credentials.refreshToken;
  if (!refreshToken) {
    throw new MicrosoftApiError("Microsoft sign-in expired or access was revoked. Reconnect with Microsoft in Settings.", {
      status: 401,
      code: "invalid_grant",
      detail: "invalid_grant",
    });
  }

  const work = (async () => {
    const tokens = await refreshMicrosoftToken({
      refreshToken,
      tenantId: current.credentials.tenantId,
      signal: options.signal,
    });
    const stored = get("account", a.id);
    if (stored && stored.provider === "microsoft" && stored.email.toLowerCase() === a.email.toLowerCase()) {
      const nextCredentials = {
        ...stored.credentials,
        accessToken: tokens.accessToken,
        accessTokenExpiresAt: tokens.expiresAt,
        refreshToken: tokens.refreshToken || stored.credentials.refreshToken,
      };
      put("account", a.id, { ...stored, credentials: nextCredentials });
      a.credentials = nextCredentials;
    }
    return tokens.accessToken;
  })();

  pendingRefreshes.set(a.id, work);
  try {
    return await work;
  } finally {
    if (pendingRefreshes.get(a.id) === work) pendingRefreshes.delete(a.id);
  }
}

export async function microsoftProfile(accessToken: string, signal?: AbortSignal): Promise<{ email: string }> {
  const response = await microsoftApi.fetch(
    `${MICROSOFT_GRAPH_ORIGIN}/v1.0/me?$select=mail,userPrincipalName`,
    {
      headers: { Authorization: `Bearer ${accessToken}`, Accept: "application/json" },
      redirect: "error",
      signal: combineSignals(30000, signal),
    },
  );
  const raw = (await readBoundedBytes(response, 256 * 1024)).toString("utf8");
  let data: Record<string, unknown> = {};
  try { data = raw ? JSON.parse(raw) as Record<string, unknown> : {}; } catch { /* non-JSON */ }
  if (!response.ok) {
    const err = data.error as { code?: string; message?: string } | undefined;
    throw new MicrosoftApiError("Could not read your Microsoft profile.", {
      status: response.status,
      code: err?.code || "HTTP_ERROR",
      detail: err?.code,
    });
  }
  const email = (typeof data.mail === "string" && data.mail.trim()) ||
    (typeof data.userPrincipalName === "string" && data.userPrincipalName.trim()) ||
    "";
  if (!email) throw new MicrosoftApiError("Microsoft did not return an email address for this account.", { status: 400, code: "PROFILE_MISSING_EMAIL" });
  return { email };
}

function resolveGraphUrl(pathOrUrl: string): string {
  if (pathOrUrl.startsWith("/v1.0/")) return `${MICROSOFT_GRAPH_ORIGIN}${pathOrUrl}`;
  if (isSafeGraphNextLink(pathOrUrl)) return pathOrUrl;
  throw new Error("Refusing to follow an unexpected Microsoft Graph URL.");
}

export async function microsoftGraphJson<T>(
  a: StoredAccount,
  pathOrUrl: string,
  options: {
    method?: string;
    headers?: Record<string, string>;
    body?: string | Uint8Array;
    timeout?: number;
    signal?: AbortSignal;
    maxBytes?: number;
    retryAuth?: boolean;
  } = {},
): Promise<T> {
  const buffer = await microsoftGraphRequest(a, pathOrUrl, {
    ...options,
    headers: { Accept: "application/json", ...(options.headers || {}) },
    maxBytes: options.maxBytes ?? 4 * 1024 * 1024,
  });
  if (!buffer.length) return undefined as T;
  return JSON.parse(buffer.toString("utf8")) as T;
}

export async function microsoftGraphRequest(
  a: StoredAccount,
  pathOrUrl: string,
  options: {
    method?: string;
    headers?: Record<string, string>;
    body?: string | Uint8Array;
    timeout?: number;
    signal?: AbortSignal;
    maxBytes?: number;
    retryAuth?: boolean;
  } = {},
): Promise<Buffer> {
  const url = resolveGraphUrl(pathOrUrl);
  const timeout = options.timeout ?? 30000;
  const maxBytes = options.maxBytes ?? 4 * 1024 * 1024;
  let token = await ensureMicrosoftAccessToken(a, { signal: options.signal });

  for (let attempt = 0; attempt < 2; attempt++) {
    const response = await microsoftApi.fetch(url, {
      method: options.method || "GET",
      headers: { ...(options.headers || {}), Authorization: `Bearer ${token}` },
      body: options.body as BodyInit | undefined,
      redirect: "error",
      signal: combineSignals(timeout, options.signal),
    });
    if (response.status === 401 && attempt === 0 && options.retryAuth !== false) {
      await response.body?.cancel?.().catch(() => {});
      token = await ensureMicrosoftAccessToken(a, { forceRefresh: true, signal: options.signal });
      continue;
    }
    if (!response.ok) {
      let detail: string | { code?: string; message?: string } | undefined;
      let code = response.status === 401 ? "invalid_token" : response.status === 403 ? "ACCESS_DENIED" : response.status === 429 ? "RATE_LIMIT" : "HTTP_ERROR";
      try {
        const text = (await readBoundedBytes(response, 256 * 1024)).toString("utf8");
        const parsed = text ? JSON.parse(text) as { error?: { code?: string; message?: string } | string } : {};
        if (typeof parsed.error === "string") {
          detail = parsed.error;
          code = parsed.error;
        } else if (parsed.error && typeof parsed.error === "object") {
          detail = parsed.error;
          if (typeof parsed.error.code === "string") code = parsed.error.code;
        }
      } catch { /* ignore body parse failures on error */ }
      throw new MicrosoftApiError(
        response.status === 401
          ? "Microsoft sign-in was rejected or revoked. Reconnect with Microsoft in Settings."
          : response.status === 403
            ? "Microsoft mailbox access was denied. Check account permissions or organization policy."
            : response.status === 429
              ? "Microsoft Graph rate limit reached. Try again shortly."
              : `Microsoft Graph request failed (${response.status}).`,
        { status: response.status, code, detail },
      );
    }
    if (response.status === 204 || response.status === 202) {
      await response.body?.cancel?.().catch(() => {});
      return Buffer.alloc(0);
    }
    return readBoundedBytes(response, maxBytes);
  }
  throw new MicrosoftApiError("Microsoft sign-in was rejected or revoked. Reconnect with Microsoft in Settings.", { status: 401, code: "invalid_token", detail: "invalid_token" });
}

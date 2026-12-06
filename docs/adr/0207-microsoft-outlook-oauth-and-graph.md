# ADR 0207: Native Outlook and Microsoft 365 OAuth and Microsoft Graph Mail

- Status: Accepted
- Date: 2026-12-06
- Issue: #328

## Context

Emc² previously supported Gmail OAuth and generic/preset IMAP accounts, but lacked native Microsoft delegated OAuth and Microsoft Graph mail operations. Organizations on Microsoft 365 commonly disable basic auth and require delegated OAuth with tenant and admin-consent controls.

## Decision

1. **Provider identity and configuration**: Add `"microsoft"` to `Provider` (`Outlook / Microsoft 365`), reusing the existing Outlook provider mark in `src/ui/provider-marks.ts`. Store `MICROSOFT_CLIENT_ID`, optional `MICROSOFT_CLIENT_SECRET`, and optional `MICROSOFT_TENANT_ID` (default `"common"`, supporting `common`, `consumers`, `organizations`, or a tenant GUID/domain) through the existing configuration flow (`server/config.ts`, `POST /api/config`, and Settings).
2. **Delegated OAuth with PKCE**: Implement `POST /api/oauth/microsoft/start`, `GET /api/oauth/microsoft`, and `GET /api/oauth/microsoft/callback` in `server/index.ts` and `server/microsoft-api.ts` using single-use launch tokens, PKCE S256, `httpOnly` state cookies scoped to `/api/oauth/microsoft/callback`, and delegated scopes `offline_access openid User.Read Mail.ReadWrite Mail.Send`. Extend `desktop/navigation.ts` to allow `/api/oauth/microsoft` external browser handoff.
3. **Encrypted token storage and rotation**: Persist Microsoft `refreshToken`, `accessToken`, `accessTokenExpiresAt`, and `tenantId` inside the existing encrypted `account` store (`server/store.ts`). Refresh tokens serialize per-account in `ensureMicrosoftAccessToken` and persist rotated refresh tokens atomically.
4. **Clear, credential-safe outcomes**: Map Microsoft OAuth and AADSTS errors (`access_denied`, `AADSTS90094`, `AADSTS50020`, `AADSTS53003`, `invalid_grant`, etc.) to fixed product copy without echoing tokens, client secrets, or raw provider error payloads. Failed Microsoft accounts offer a direct `Reconnect with Microsoft` action in Settings.
5. **Microsoft Graph mail operations**: Implement `providers.microsoft` in `server/providers.ts` and attachment download in `server/attachment-download.ts` using Microsoft Graph v1.0 (`/me/mailFolders/inbox/messages`, `/me/messages/:id/$value`, `PATCH /me/messages/:id`, `POST /me/messages/:id/move`, `POST /$batch`, `POST /me/sendMail`, `/me/mailFolders/sentitems/messages`, and `$search`). Validate `@odata.nextLink` against `https://graph.microsoft.com/v1.0/` and preserve partial sync batches before raising errors.
6. **Account isolation and send duplicate protection**: Every Graph call uses only the target account's encrypted tokens. Sending flows through the existing `Outbox` state machine (`MicrosoftApiError` exposes `response.status` so pre-acceptance 4xx rejections remain retryable while post-submission/5xx failures become `unknown` to prevent duplicate sends).

## Verification Scope

Automated tests (`server/microsoft.test.ts`, `desktop/navigation.test.ts`, `src/onboarding.test.tsx`) verify OAuth, cancellation, tenant/consent errors, reconnect, revocation, encrypted storage, pagination, partial failures, account isolation, actions, and outbox duplicate protection against mocked OAuth and Microsoft Graph responses. Live personal Outlook and Microsoft 365 tenant sign-in, sync, and send require a separate authorized test-tenant check before claiming live-provider proof.

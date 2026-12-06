import { useContext, useEffect, useMemo, useState, type FormEvent } from "react";
import {
  normalizeNotificationSender, notificationExceptionLimit, notificationThread, type AccountNotificationPolicy,
} from "../../shared/notification-policy";
import type { Account, RendererMail } from "../../shared/types";
import type { Api } from "../api";
import { accountLabel } from "../mail-ui";
import { PrivacyContext } from "../ui/Privacy";

const timeZones = ["UTC", ...Intl.supportedValuesOf("timeZone").filter(zone => zone !== "UTC")];
const localZone = Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
const conversationDate = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
const modes = { all: "All mail", attention: "Needs attention", off: "Off" } as const;
const threadKey = (thread: AccountNotificationPolicy["threads"][number]) => `${thread.kind}:${thread.id}`;

export function AccountNotificationSettings({ accounts, messages, api }: {
  accounts: Account[];
  messages: RendererMail[];
  api: Api;
}) {
  const { on: privacy } = useContext(PrivacyContext);
  const [selected, setSelected] = useState<string>();
  const account = accounts.find(item => item.id === selected) ?? accounts[0];
  return <>
    <h2>Account policies</h2>
    <p className="note">These rules apply to both in-app and system new-mail notices. They do not change your inbox, unread counts, errors or send status.</p>
    {account ? <>
      <div className="settings-group account-notification-policy">
        <label className="settings-row"><span>Account</span>
          <select value={accounts.indexOf(account)} onChange={event => setSelected(accounts[Number(event.target.value)]?.id)}>
            {accounts.map((item, index) => <option value={index} key={item.id}>{accountLabel(item, index, privacy, accounts)}</option>)}
          </select>
        </label>
      </div>
      <AccountPolicyForm key={account.id} accountId={account.id} messages={messages} api={api} />
    </> : <p className="note">Connect an account to set its notification policy.</p>}
  </>;
}

function AccountPolicyForm({ accountId, messages, api }: { accountId: string; messages: RendererMail[]; api: Api }) {
  const { on: privacy } = useContext(PrivacyContext);
  const endpoint = `/accounts/${encodeURIComponent(accountId)}/notification-policy`;
  const [attempt, setAttempt] = useState(0);
  const [saved, setSaved] = useState<AccountNotificationPolicy>();
  const [draft, setDraft] = useState<AccountNotificationPolicy>();
  const [saving, setSaving] = useState(false);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const [sender, setSender] = useState("");
  const [query, setQuery] = useState("");
  const [thread, setThread] = useState("");
  useEffect(() => {
    const abort = new AbortController();
    void api<AccountNotificationPolicy>(endpoint, "GET", undefined, abort.signal).then(value => {
      if (!abort.signal.aborted) { setSaved(value); setDraft(value); }
    }).catch(() => { if (!abort.signal.aborted) setError("Could not load this account’s notification policy."); });
    return () => abort.abort();
  }, [api, endpoint, attempt]);
  useEffect(() => {
    if (privacy) { setSender(""); setQuery(""); setThread(""); }
  }, [privacy]);
  const conversations = useMemo(() => {
    const latest = new Map<string, { mail: RendererMail; rule: AccountNotificationPolicy["threads"][number] }>();
    if (!privacy) for (const mail of messages) {
      if (mail.accountId !== accountId) continue;
      const rule = notificationThread(mail);
      if (!rule) continue;
      const key = threadKey(rule);
      const previous = latest.get(key);
      if (!previous || mail.date > previous.mail.date) latest.set(key, { mail, rule });
    }
    const counts = new Map<string, number>();
    return new Map(Array.from(latest, ([key, { mail, rule }]) => {
      const title = mail.subject || "No subject";
      const detail = [mail.sender || mail.address, Number.isFinite(mail.date) ? conversationDate.format(mail.date) : ""].filter(Boolean).join(" · ");
      const label = detail ? `${title} — ${detail}` : title;
      const count = (counts.get(label) ?? 0) + 1;
      counts.set(label, count);
      return [key, { title, label: count > 1 ? `${label} (${count})` : label, rule }];
    }));
  }, [accountId, messages, privacy]);
  if (!draft || !saved) return error
    ? <p className="note"><span role="alert">{error}</span>{" "}
      <button className="button" type="button" onClick={() => { setError(""); setAttempt(value => value + 1); }}>Retry</button></p>
    : <p className="note" role="status">Loading account policy…</p>;
  const edit = (value: Partial<AccountNotificationPolicy>) => {
    setDraft({ ...draft, ...value }); setStatus(""); setError("");
  };
  const dirty = JSON.stringify(draft) !== JSON.stringify(saved);
  const quiet = draft.quietHours;
  const editHours = (value: Partial<NonNullable<typeof quiet>>) => { if (quiet) edit({ quietHours: { ...quiet, ...value } }); };
  const addSender = () => {
    const value = normalizeNotificationSender(sender);
    if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value)) { setError("Enter one complete sender email address."); return; }
    if (!draft.senders.includes(value)) edit({ senders: [...draft.senders, value] });
    setSender("");
  };
  const available = Array.from(conversations).filter(([key, { title }]) =>
    (!query.trim() || title.toLowerCase().includes(query.trim().toLowerCase())) &&
    !draft.threads.some(rule => threadKey(rule) === key)).slice(0, 100);
  const save = async (event: FormEvent) => {
    event.preventDefault();
    if (!dirty || saving) return;
    if (quiet && quiet.start === quiet.end) { setError("Choose different start and end times."); return; }
    setSaving(true); setError(""); setStatus("");
    try {
      const value = await api<AccountNotificationPolicy>(endpoint, "PUT", draft);
      setSaved(value); setDraft(value); setStatus("Policy saved.");
    } catch { setError("Could not save this account’s policy. Your edits are still here."); }
    finally { setSaving(false); }
  };
  return <form className="settings-group account-notification-policy" onSubmit={event => void save(event)}>
    <label className="settings-row"><span>New-mail policy</span>
      <select aria-label="New-mail policy" value={draft.mode} disabled={saving}
        onChange={event => edit({ mode: event.target.value as AccountNotificationPolicy["mode"] })}>
        {Object.entries(modes).map(([id, label]) => <option value={id} key={id}>{label}</option>)}
      </select>
    </label>
    <p className="note">Needs attention alerts for new unread mail in Primary. Off blocks all new-mail alerts for this account, including exceptions.</p>
    <label className="settings-row"><span>Quiet hours</span>
      <input aria-label="Quiet hours" type="checkbox" role="switch" checked={!!quiet} disabled={saving}
        onChange={event => edit({ quietHours: event.target.checked ? { start: "22:00", end: "07:00", timeZone: localZone } : null })} />
    </label>
    {quiet && <>
      <label className="settings-row"><span>From</span><input type="time" required value={quiet.start} disabled={saving} onChange={event => editHours({ start: event.target.value })} /></label>
      <label className="settings-row"><span>Until</span><input type="time" required value={quiet.end} disabled={saving} onChange={event => editHours({ end: event.target.value })} /></label>
      <label className="settings-row"><span>Time zone</span>
        <select value={quiet.timeZone} disabled={saving} onChange={event => editHours({ timeZone: event.target.value })}>
          {!timeZones.includes(quiet.timeZone) && <option>{quiet.timeZone}</option>}
          {timeZones.map(zone => <option key={zone}>{zone}</option>)}
        </select>
      </label>
    </>}
    <details className="settings-help">
      <summary>Sender and conversation exceptions</summary>
      <p className="note">Exceptions bypass quiet hours and Needs attention, but not Off or the global channel switches.</p>
      {privacy ? <p className="note">Turn off Privacy to view or edit exceptions.</p> : <>
        <label className="settings-row"><span>Sender address</span>
          <input type="text" autoComplete="off" value={sender} maxLength={254} disabled={saving} onChange={event => setSender(event.target.value)} />
        </label>
        <button className="button" type="button" disabled={saving || !sender.trim() || draft.senders.length >= notificationExceptionLimit} onClick={addSender}>Add sender</button>
        {draft.senders.map(address => <div className="settings-row" key={address}>
          <span>{address}</span><button className="button" type="button" aria-label={`Remove sender ${address}`} disabled={saving}
            onClick={() => edit({ senders: draft.senders.filter(item => item !== address) })}>Remove</button>
        </div>)}
        <label className="settings-row"><span>Find cached conversations</span>
          <input type="search" value={query} disabled={saving} onChange={event => { setQuery(event.target.value); setThread(""); }} />
        </label>
        <label className="settings-row stacked"><span>Conversation</span>
          <select value={thread} disabled={saving || !available.length} onChange={event => setThread(event.target.value)}>
            <option value="">{available.length ? "Choose a conversation" : "No matching conversations"}</option>
            {available.map(([key, { label }]) => <option value={key} key={key}>{label}</option>)}
          </select>
        </label>
        <button className="button" type="button" disabled={saving || !thread || draft.threads.length >= notificationExceptionLimit} onClick={() => {
          const choice = conversations.get(thread);
          if (choice) { edit({ threads: [...draft.threads, choice.rule] }); setThread(""); }
        }}>Add conversation</button>
        {draft.threads.map((rule, index) => <div className="settings-row" key={threadKey(rule)}>
          <span>{conversations.get(threadKey(rule))?.label ?? `Saved conversation ${index + 1}`}</span>
          <button className="button" type="button" aria-label={`Remove conversation exception ${index + 1}`} disabled={saving}
            onClick={() => edit({ threads: draft.threads.filter(item => item !== rule) })}>Remove</button>
        </div>)}
      </>}
    </details>
    <div className="settings-row">
      <button className="button" type="submit" disabled={saving || !dirty}>{saving ? "Saving…" : "Save policy"}</button>
      {status && <span role="status">{status}</span>}
      {error && <span role="alert">{error}</span>}
    </div>
  </form>;
}

import { useContext, useEffect, useRef, useState } from "react";
import { autoLabelPreviewLimit, type AutoLabel, type AutoLabelDefinition, type AutoLabelPreview } from "../../shared/auto-labels";
import { inboxTabs } from "../../shared/inbox-tabs";
import type { Account } from "../../shared/types";
import type { Api } from "../api";
import { accountLabel } from "../mail-ui";
import { tabName } from "../mail/format";
import { PrivateField } from "../ui/PrivateField";
import { PrivacyContext, Redact } from "../ui/Privacy";
import { Notice, useFeedbackState } from "../ui/Toasts";

/** Create, edit and preview local labels for one account at a time. */
export function AutoLabelSettings({ labels, accounts, ai, api, onChanged, onView }: {
  labels: AutoLabel[];
  accounts: Account[];
  ai: boolean;
  api: Api;
  onChanged: () => Promise<unknown>;
  onView?: (label: AutoLabel) => void;
}) {
  const { on: privacy } = useContext(PrivacyContext);
  const [editor, setEditor] = useState<{ definition: AutoLabelDefinition; previous?: AutoLabel }>();
  const [preview, setPreview] = useState<AutoLabelPreview>();
  const [applyPreview, setApplyPreview] = useState(false);
  const [busy, setBusy] = useState<"preview" | "save" | "remove">();
  const [error, setError] = useFeedbackState();
  const request = useRef<AbortController>(undefined);
  useEffect(() => () => request.current?.abort(), []);

  const clearPreview = () => {
    setPreview(undefined);
    setApplyPreview(false);
    setError("");
  };
  const open = (previous?: AutoLabel) => {
    clearPreview();
    const { accountId, name, match, tab } = previous ?? {
      accountId: accounts[0]?.id ?? "", name: "", match: { kind: "filter", query: "" } as const, tab: null,
    };
    setEditor({ definition: { accountId, name, match, tab }, previous });
  };
  const change = (patch: Partial<AutoLabelDefinition>) => {
    clearPreview();
    setEditor(current => current && ({ ...current, definition: { ...current.definition, ...patch } }));
  };
  const perform = async (action: NonNullable<typeof busy>, operation: (signal: AbortSignal) => Promise<void>) => {
    if (request.current) return;
    const controller = new AbortController();
    request.current = controller;
    setBusy(action);
    setError("");
    try { await operation(controller.signal); }
    catch (failure) {
      if (!controller.signal.aborted) setError(failure instanceof Error ? failure.message : "Auto Label action failed.");
    } finally {
      request.current = undefined;
      if (!controller.signal.aborted) setBusy(undefined);
    }
  };
  const refresh = async () => {
    try { await onChanged(); }
    catch { setError("Change saved. Refresh the inbox to see it."); }
  };
  const definition = editor?.definition;
  const match = definition?.match;
  const ready = !!definition?.accountId && !!definition.name.trim() &&
    (match?.kind === "filter" ? !!match.query.trim() : !!match?.prompt.trim() && ai);
  return <div className="settings-group">
    <div className="rule-row">
      <div><h2>Auto Labels</h2><span>Label new mail automatically. You can also send matches to an Inbox tab.</span></div>
      <button type="button" className="button" disabled={!accounts.length || !!editor || !!busy} onClick={() => open()}>New Auto Label</button>
    </div>
    {labels.map((label, index) => {
      const owner = accounts.findIndex(account => account.id === label.accountId);
      const displayName = privacy ? `Auto Label ${index + 1}` : label.name;
      return <div className="rule-row" key={label.id}>
        <div><p>{displayName}</p><span>{owner >= 0 ? `${accountLabel(accounts[owner], owner, privacy, accounts)} · ` : ""}
          {label.match.kind === "ai" ? "AI rule" : "Filter"}{label.tab && ` · ${tabName(label.tab)}`}</span></div>
        <div className="form-actions">
          {onView && <button type="button" className="link" disabled={!!busy} onClick={() => onView(label)}>View mail</button>}
          <button type="button" className="link" disabled={!!busy} aria-label={`Edit ${displayName}`} onClick={() => open(label)}>Edit</button>
          <button type="button" className="link" disabled={!!busy} aria-label={`Remove ${displayName}`} onClick={() => void perform("remove", async signal => {
            await api(`/auto-labels/${label.id}`, "DELETE", { revision: label.revision }, signal);
            if (editor?.previous?.id === label.id) { setEditor(undefined); clearPreview(); }
            await refresh();
          })}>Remove</button>
        </div>
      </div>;
    })}
    {editor && definition && match && <form className="settings-form" aria-label="Auto Label editor" onSubmit={event => {
      event.preventDefault();
      if (!preview || !ready) return;
      void perform("save", async signal => {
        try { await api("/auto-labels", "POST", { token: preview.token, applyPreview }, signal); }
        catch (failure) { setPreview(undefined); throw failure; }
        setEditor(undefined);
        clearPreview();
        await refresh();
      });
    }}>
      <label>Account
        <select value={definition.accountId} disabled={!!busy || !!editor.previous} onChange={event => change({ accountId: event.target.value })}>
          {accounts.map((account, index) => <option key={account.id} value={account.id}>{accountLabel(account, index, privacy, accounts)}</option>)}
        </select>
      </label>
      <PrivateField label="Label name" maxLength={60} value={definition.name} required disabled={!!busy} onChange={name => change({ name })} />
      <label>Match using
        <select value={match.kind} disabled={!!busy} onChange={event => change({
          match: event.target.value === "ai" ? { kind: "ai", prompt: "" } : { kind: "filter", query: "" },
        })}>
          <option value="filter">Mail search filter</option>
          <option value="ai">Plain-language AI rule</option>
        </select>
      </label>
      {match.kind === "filter" ? <>
        <PrivateField label="Search filter" maxLength={500} value={match.query} required disabled={!!busy} onChange={query => change({ match: { kind: "filter", query } })} />
        <p className="note">Use the same filters as search, such as <code>from:github.com subject:failed</code>.</p>
      </> : <>
        <PrivateField label="What should match?" value={match.prompt} required multiline disabled={!!busy} onChange={prompt => change({ match: { kind: "ai", prompt } })} />
        <p className="note">{ai ? "Preview and future matches send the sender, subject and a short preview to your configured AI sorter." : "Connect an AI sorter in Google and connections to use plain-language rules."}</p>
      </>}
      <label>Move matches to
        <select value={definition.tab ?? ""} disabled={!!busy} onChange={event => change({ tab: inboxTabs.find(tab => tab.id === event.target.value)?.id ?? null })}>
          <option value="">Label only</option>
          {inboxTabs.map(tab => <option key={tab.id} value={tab.id}>{tab.label}</option>)}
        </select>
      </label>
      <div className="form-actions">
        <button type="button" className="button" disabled={!ready || !!busy} onClick={() => {
          clearPreview();
          void perform("preview", async signal => setPreview(await api<AutoLabelPreview>("/auto-labels/preview", "POST", {
            definition, ...(editor.previous ? { edit: { id: editor.previous.id, revision: editor.previous.revision } } : {}),
          }, signal)));
        }}>{busy === "preview" ? "Checking recent mail…" : "Preview matches"}</button>
      </div>
      {preview && <div aria-label="Auto Label preview" aria-live="polite">
        <p>{preview.matches.length} of {preview.examined} messages matched. Preview checks up to {autoLabelPreviewLimit} recent Inbox emails.</p>
        {preview.matches.length > 0 && <ul>{preview.matches.map((mail, index) => <li key={mail.id}>
          {privacy ? `Match ${index + 1}` : <Redact text={mail.subject || "(no subject)"} />}
        </li>)}</ul>}
        {preview.matches.length > 0 && <label className="settings-checkbox">
          <input type="checkbox" checked={applyPreview} disabled={!!busy} onChange={event => setApplyPreview(event.target.checked)} />
          Also apply to these preview matches
        </label>}
        {editor.previous && <p className="note">Changing the filter or prompt clears older matches for this label.</p>}
      </div>}
      <div className="form-actions">
        <button type="button" className="link" disabled={!!busy} onClick={() => { setEditor(undefined); clearPreview(); }}>Cancel</button>
        <button className="button" disabled={!ready || !preview || !!busy}>{busy === "save" ? "Saving…" : "Save Auto Label"}</button>
      </div>
    </form>}
    {error && <Notice text={error} />}
  </div>;
}

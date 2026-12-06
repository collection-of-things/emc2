import { useContext, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";
import type { Draft, GmailLabel, RendererMail as Mail, Provider, RendererState as State } from "../../shared/types";
import type { InboxDecision } from "../../shared/inbox-tabs";
import type { Api } from "../api";
import { customLabels } from "../mail-ui";
import { Address, MailPrivacy, PrivacyContext, Redact } from "../ui/Privacy";
import { Avatar } from "./Avatar";
import { ConversationReader } from "./ConversationReader";
import { OfferTimes } from "../work/OfferTimes";
import { InvitationPanel } from "../work/InvitationActions";
import { ReaderContent } from "./MessageContent";
import { mailBodyKey, useMailBody } from "../mail-body";
import { UnsubscribeAction } from "./UnsubscribeAction";
import { More, Reply, Star } from "../ui/icons";
import { tabName } from "./format";

function placementReason(decision: InboxDecision, autoLabel?: string, teachRule?: string) {
  switch (decision.source) {
    case "manual": return "You moved this email";
    case "teach": return teachRule ? `Sender Teach rule: ${teachRule}` : "Sender Teach rule";
    case "correspondent": return "You’ve written to this sender";
    case "protected": return "Protected mail, such as a reply or security alert";
    case "auto-label": return autoLabel ? `Auto Label: ${autoLabel}` : "Auto Label rule";
    case "gmail": return `Gmail category: ${tabName(decision.tab)}`;
    case "sorting": return `Sorting classification: ${decision.detail}`;
    case "pattern": return `Sender or subject matched ${tabName(decision.tab).toLowerCase()} patterns`;
    case "default": return "No other category matched";
  }
}

// Today's mail shows its time, this year's its day and time, older mail the full date.
function readerDate(date: number) {
  const value = new Date(date);
  const now = new Date();
  const time: Intl.DateTimeFormatOptions = { hour: "numeric", minute: "2-digit" };
  if (value.toDateString() === now.toDateString()) return value.toLocaleTimeString(undefined, time);
  return value.toLocaleString(undefined, {
    month: "short", day: "numeric", ...(value.getFullYear() === now.getFullYear() ? time : { year: "numeric" }),
  });
}

/**
 * An opened email: subject, then one sender line with the recipient beneath
 * and the date at the right, Gmail labels, and the body with its image consent.
 */
function SingleReader({ mail, provider, labels, busy, isMutationPending, api, onLabels, decision, onCorrectPlacement, onRemoveAutoLabel, onMenu, onMenuKey, onOpen, onChanged, onReply, onReplyAll, onForward, onPin, replyHostId, onReplyHost, onOpenDraft, onUnsnooze, onUnhandle, onChangeTime, onReviewingUnsubscribe, state, fromMeta, paper }: {
  mail: Mail;
  state?: State;
  provider?: Provider;
  labels: GmailLabel[];
  busy: boolean;
  isMutationPending?: (mail: Mail) => boolean;
  api: Api;
  onLabels: () => void;
  decision?: InboxDecision;
  onCorrectPlacement?: () => void;
  onRemoveAutoLabel?: (labelId: string) => void;
  onOpen?: (mail: Mail) => void;
  onChanged?: () => Promise<unknown>;
  onReply?: () => void;
  onReplyAll?: () => void;
  onForward?: () => void;
  onPin?: () => void;
  /* The email an inline reply is open under; the reply window renders into the host. */
  replyHostId?: string;
  onReplyHost?: (host: HTMLElement | null) => void;
  onOpenDraft?: (draft: Draft) => void;
  onReviewingUnsubscribe?: (open: boolean) => void;
  onUnsnooze?: () => void;
  onUnhandle?: () => void;
  onChangeTime?: (event: MouseEvent<HTMLElement>) => void;
  onMenu: (event: MouseEvent<HTMLElement>, mail: Mail) => void;
  onMenuKey: (event: KeyboardEvent<HTMLElement>, mail: Mail) => void;
  /* A quiet note on the sender line, just left of the date — the conversation
     reader places its "Selected for actions" text here. */
  fromMeta?: ReactNode;
  /* The dark scheme's per-message light reading surface. */
  paper?: boolean;
}) {
  const mutationBusy = busy || !!isMutationPending?.(mail);
  const { on: privacy } = useContext(PrivacyContext);
  const autoLabels = (state?.autoLabels ?? []).flatMap((label, index) => mail.autoLabels?.some(match => match.id === label.id)
    ? [{ id: label.id, name: privacy ? `Auto Label ${index + 1}` : label.name }] : []);
  const canCorrect = !mail.archived && !mail.handled && mail.direction !== "sent" && !(mail.snoozedUntil && mail.snoozedUntil > Date.now());
  const content = useMailBody(mail, api);
  const hydrated = content.mail;
  return (
    <MailPrivacy mail={mail}>
      <article className="message" tabIndex={-1} onContextMenu={(event) => onMenu(event, mail)} onKeyDown={(event) => onMenuKey(event, mail)}>
        <h1><Redact text={mail.subject || "(no subject)"} /></h1>
        <div className="message-from">
          <Avatar mail={mail} provider={provider} />
          <div className="from-text">
            <p className="from-line">
              <strong><Redact text={mail.sender} /></strong>
              <span className="from-address"><Address value={mail.address} /></span>
            </p>
            <p className="from-to">To <Redact text={mail.to} /></p>
            {mail.cc && <p className="from-to">Cc <Redact text={mail.cc}/></p>}
          </div>
          {fromMeta}
          <time dateTime={new Date(mail.date).toISOString()} title={new Date(mail.date).toLocaleString()}>
            {readerDate(mail.date)}
          </time>
          {onReply && <span className="reader-head-actions">
            {onPin && <button type="button" className="icon" aria-pressed={!!mail.pinned} aria-label={mail.pinned ? "Unpin email" : "Pin email"} title={mail.pinned ? "Unpin" : "Pin"} disabled={mutationBusy} onClick={onPin}><Star size={18} color="currentColor" /></button>}
            <button type="button" className="icon" aria-label="Reply" title="Reply" disabled={busy} onClick={onReply}><Reply size={18} color="currentColor" /></button>
            <button type="button" className="icon" aria-label="More email actions" title="More" disabled={busy} onClick={(event) => onMenu(event, mail)}><More size={18} color="currentColor" /></button>
          </span>}
        </div>
        {decision && !mail.archived && mail.direction !== "sent" && <div className="message-placement" role="group" aria-label="Inbox placement">
          <strong>Inbox placement: {tabName(decision.tab)}</strong>
          {" · "}<Redact text={placementReason(decision, autoLabels.find(label => label.id === decision.detail)?.name,
            privacy ? undefined : state?.rules.find(rule => rule.id === decision.detail)?.instruction)} />
          {canCorrect && onCorrectPlacement && <> · <button type="button" className="link" disabled={mutationBusy} onClick={onCorrectPlacement}>Correct placement</button></>}
        </div>}
        {mail.handled && <p className="message-return">
          Handled {mail.handled.by === "agent" ? <>by <Redact text={mail.handled.agentName || "an assistant"} /></> : mail.handled.by === "autopilot" ? "by Inbox autopilot" : "by you"} <time dateTime={new Date(mail.handled.at).toISOString()}>{new Date(mail.handled.at).toLocaleString()}</time>
          {mail.handled.reason && <>: <Redact text={mail.handled.reason} /></>}
          {onUnhandle && <> · <button type="button" className="link" disabled={mutationBusy} onClick={onUnhandle}>Return to inbox</button></>}
        </p>}
        {mail.snoozedUntil !== null && mail.snoozedUntil > Date.now() && <p className="message-return">
          Returns to Inbox <time dateTime={new Date(mail.snoozedUntil).toISOString()}>{new Date(mail.snoozedUntil).toLocaleString()}</time> (local time)
          {onUnsnooze && <> · <button type="button" className="link" disabled={mutationBusy} onClick={onUnsnooze}>Return to inbox</button></>}
          {onChangeTime && <> · <button type="button" className="link" disabled={mutationBusy} onClick={onChangeTime}>Change time</button></>}
        </p>}
        {hydrated && <InvitationPanel key={`invitation:${mailBodyKey(mail)}`} mail={hydrated} api={api} onOpenDraft={onOpenDraft} onChanged={onChanged} />}
        {!hydrated && <p role="status">{content.error || "Loading cached email…"}{content.error && <> <button type="button" className="link" onClick={content.retry}>Try again</button></>}</p>}
        {hydrated && <ReaderContent api={api} key={`content:${mailBodyKey(mail)}`} mail={hydrated} paper={paper}
          loadContent={(id) => api(`/messages/${encodeURIComponent(id)}/content`, "POST")}
          loadImages={(id) => api(`/messages/${encodeURIComponent(id)}/images`, "POST")} />}
        <footer className="reader-secondary-tools">
        {hydrated && <UnsubscribeAction key={`unsubscribe:${mailBodyKey(mail)}`} mail={hydrated} api={api} busy={mutationBusy} onOpenDraft={onOpenDraft} onReviewing={onReviewingUnsubscribe} />}
        {state && onOpenDraft && <OfferTimes key={`offers:${mail.id}`} mail={mail} state={state} api={api} onOpenDraft={onOpenDraft} />}
        {autoLabels.length > 0 && <div className="message-labels">
          <span className="reader-labels" aria-label="Auto Labels">
            {autoLabels.map(label => <span className="reader-label" key={label.id}><Redact text={label.name} />
              {canCorrect && onRemoveAutoLabel && <> · <button type="button" className="link" aria-label={`Remove ${label.name} from this email`} disabled={mutationBusy}
                onClick={() => onRemoveAutoLabel(label.id)}>Remove from this email</button></>}
            </span>)}
          </span>
        </div>}
        {provider === "gmail" && (
          <div className="message-labels">
            <span className="reader-labels">
              {customLabels(mail, labels).filter((label) => mail.labelIds?.includes(label.id)).map((label) =>
                <span className="reader-label" key={label.id}><Redact text={label.name} /></span>)}
              {customLabels(mail, labels).every((label) => !mail.labelIds?.includes(label.id)) && <Redact text="No labels" />}
            </span>
            <button className="link" disabled={mutationBusy} onClick={onLabels}>Edit labels</button>
          </div>
        )}
        </footer>
        {replyHostId === mail.id
          ? <div className="reader-reply-host" ref={onReplyHost} />
          : (onReply || onForward) && <div className="reader-reply-actions">
            {onReply && <button type="button" disabled={busy} onClick={onReply}><Reply size={16} color="currentColor" />Reply</button>}
            {onReplyAll && (!!mail.cc || /[,;]/.test(mail.to || "")) && <button type="button" disabled={busy} onClick={onReplyAll}><ReplyAllGlyph />Reply all</button>}
            {onForward && <button type="button" className="reader-forward" disabled={busy} onClick={onForward}><Reply size={16} color="currentColor" />Forward</button>}
          </div>}
      </article>
    </MailPrivacy>
  );
}

function ReplyAllGlyph() {
  return <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <path d="M7 14 2 9l5-5" /><path d="M12 14 7 9l5-5" /><path d="M7 9h8.5a5.5 5.5 0 0 1 0 11H13" />
  </svg>;
}

// Only the selected message receives callbacks that close over the App action target.
export function Reader(props: Parameters<typeof SingleReader>[0]) {
  if (!props.onOpen || !props.onChanged) return <SingleReader {...props} />;
  return <ConversationReader key={JSON.stringify([props.mail.accountId, props.mail.id])}
    mail={props.mail} gmail={props.provider === "gmail"} api={props.api} busy={props.busy}
    onChanged={props.onChanged} onSelect={props.onOpen} onMenu={props.onMenu} onMenuKey={props.onMenuKey}
    renderMessage={(mail, fromMeta) => <SingleReader {...props} mail={mail}
      provider={mail.id === props.mail.id ? props.provider : undefined}
      onReply={mail.id === props.mail.id ? props.onReply : undefined}
      onReplyAll={mail.id === props.mail.id ? props.onReplyAll : undefined}
      onPin={mail.id === props.mail.id ? props.onPin : undefined}
      onForward={mail.id === props.mail.id ? props.onForward : undefined}
      onUnsnooze={mail.id === props.mail.id ? props.onUnsnooze : undefined}
      onUnhandle={mail.id === props.mail.id ? props.onUnhandle : undefined}
      onChangeTime={mail.id === props.mail.id ? props.onChangeTime : undefined}
      state={mail.id === props.mail.id ? props.state : undefined}
      decision={mail.id === props.mail.id ? props.decision : undefined}
      onCorrectPlacement={mail.id === props.mail.id ? props.onCorrectPlacement : undefined}
      onRemoveAutoLabel={mail.id === props.mail.id ? props.onRemoveAutoLabel : undefined}
      fromMeta={fromMeta} />} />;
}

/** The reading pane whenever no email is open: empty, loading or idle. */
export function ReaderEmpty({ selected, openKey, loading = false }: { selected: boolean; openKey: string; loading?: boolean }) {
  return (
    <div className="reader-empty">
      <span className="reader-empty-mark" aria-hidden="true"><span className="empty-mark-glyph" /></span>
      <p className="empty-title">No email open</p>
      <p className={loading ? "reader-empty-hint reader-empty-hint-reserved" : "reader-empty-hint"}>{selected ? <>Press <kbd>{openKey}</kbd> to open the selected email.</> : "Choose an email to read it here."}</p>
    </div>
  );
}

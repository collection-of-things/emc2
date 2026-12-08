import { randomUUID } from "node:crypto";
import { z } from "zod";
import type { MailSummary } from "../shared/types.js";
import type { ReplyReminder, ReplyReminderAnchor } from "../shared/reply-reminders.js";
import { conversationMembers } from "./conversation-members.js";
import { all, get, put, withMailSummaries } from "./store.js";

export const reminderAtSchema = z.number().int().positive().max(8.64e15);
export const reminderPreferencesSchema = z.object({
  time: z.string().regex(/^(?:[01]\d|2[0-3]):[0-5]\d$/),
  weekdaysOnly: z.boolean(),
}).strict();

type Evidence = ReplyReminderAnchor & Pick<MailSummary, "address" | "direction">;

export function laterReply(source: ReplyReminderAnchor, candidates: Iterable<Evidence>, ownAddresses: ReadonlySet<string>): Evidence | undefined {
  if (!source.messageId && !source.threadId) return;
  // Give the synthetic sent anchor the same shape as imported envelopes.
  const anchor: Evidence = { ...source, address: "", direction: "sent" };
  const members = conversationMembers([anchor], candidates);
  const descendants = new Set([source.messageId].filter(Boolean));
  const linked = new Set<string>();
  let expanded = true;
  while (expanded) {
    expanded = false;
    for (const mail of members) {
      if (mail.date <= source.date || linked.has(mail.id)) continue;
      if ((source.threadId && source.threadId === mail.threadId) ||
          [mail.inReplyTo, ...(mail.references ?? [])].some(id => id && descendants.has(id))) {
        linked.add(mail.id);
        if (mail.messageId && !descendants.has(mail.messageId)) {
          descendants.add(mail.messageId);
          expanded = true;
        }
      }
    }
  }
  const seen = new Set(members.filter(mail => mail.direction === "sent" || mail.date <= source.date ||
    ownAddresses.has(mail.address.trim().toLowerCase())).map(mail => mail.messageId).filter(Boolean));
  return members.filter(mail => mail.id !== source.id && linked.has(mail.id) && mail.direction !== "sent" &&
    mail.address.trim() && !ownAddresses.has(mail.address.trim().toLowerCase()) &&
    (!mail.messageId || !seen.has(mail.messageId)))
    .sort((a, b) => a.date - b.date || a.id.localeCompare(b.id))[0];
}

export function reminderAnchor(mail: ReplyReminderAnchor): ReplyReminderAnchor {
  const { id, accountId, date, messageId, threadId, inReplyTo, references } = mail;
  return { id, accountId, date, messageId, threadId, inReplyTo, references };
}

export function upsertReminder(source: ReplyReminderAnchor, subject: string, dueAt: number, id: string = randomUUID()): ReplyReminder {
  const related = all("replyReminder").filter(item => item.source.accountId === source.accountId);
  const existing = related.find(item => item.source.id === source.id ||
    (source.messageId && item.source.messageId === source.messageId));
  const reminder = { id: existing?.id ?? id, source: reminderAnchor(source), subject, dueAt };
  if (!existing && related.length >= 100) throw new Error("Cancel an older no-reply reminder before adding another.");
  put("replyReminder", reminder.id, reminder);
  return reminder;
}

export async function replyReminders(): Promise<ReplyReminder[]> {
  const initial = all("replyReminder");
  if (!initial.some(item => !item.reply)) return initial;
  return withMailSummaries(summaries => {
    const accounts = all("account");
    const ownAddresses = new Set(accounts.map(account => account.email.trim().toLowerCase()));
    const reminders = all("replyReminder");
    const byAccount = new Map<string, MailSummary[]>();
    for (const reminder of reminders) if (!reminder.reply && !byAccount.has(reminder.source.accountId)) byAccount.set(reminder.source.accountId, []);
    for (const mail of summaries) byAccount.get(mail.accountId)?.push(mail);
    return reminders.map(item => {
      if (item.reply) return item;
      const candidates = byAccount.get(item.source.accountId) ?? [];
      const sent = candidates.find(mail => mail.direction === "sent" && (mail.id === item.source.id ||
        (item.source.messageId && mail.messageId === item.source.messageId)));
      const source = sent ? reminderAnchor(sent) : item.source;
      const reply = laterReply(source, candidates, ownAddresses);
      if (!reply) return item;
      const cleared = { ...item, reply: { id: reply.id, date: reply.date, address: reply.address } };
      put("replyReminder", item.id, cleared);
      return cleared;
    });
  });
}

export function requireReminderTime(at: number, after = Date.now()): void {
  if (at <= after || at > after + 366 * 86400000) throw new Error("Choose a reminder time after sending and within one year.");
}

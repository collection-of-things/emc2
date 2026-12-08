import { matchingRule, type RuleMail } from "../shared/rules.js";
import { z } from "zod";
import { jevProviderOf, jevProviders } from "../shared/types.js";
import type { Rule } from "../shared/types.js";

const classification = z.object({
  category: z.enum(["important", "other"]),
  relevance: z.union([z.literal(1), z.literal(2), z.literal(3)]),
  reason: z.string().max(200),
});
export type Sorting = z.infer<typeof classification>;
// Raised when an AI provider is configured but could not answer, so mail
// falls back to local sorting and the user is told which provider failed.
export class SortingUnavailable extends Error {}
export function sortMail(
  mail: RuleMail,
  rules: Rule[],
) {
  const rule = matchingRule(mail, rules);
  if (rule)
    return {
      category: rule.category,
      relevance: rule.relevance,
      reason: rule.instruction,
    };
  const text = `${mail.subject} ${mail.preview}`.slice(0, 4096);
  // "confirm" somewhere before "code": the confirm.*code expression rescanned
  // the whole remainder at every position. A literal scan is linear.
  const lower = text.toLowerCase();
  const confirm = lower.indexOf("confirm");
  if (
    /verification|security|declined|failed|password|sign.in/i.test(text) ||
    (confirm >= 0 && lower.indexOf("code", confirm + 7) >= 0)
  )
    return {
      // Codes and security notices are time-sensitive, so they count as important.
      category: "important" as const,
      relevance: 3 as const,
      reason: "Account or security alert",
    };
  if (
    /action required|please (review|reply|confirm)|meeting|invitation|itinerary|flight|deadline|invoice|receipt/i.test(
      text,
    )
  )
    return {
      category: "important" as const,
      relevance: 3 as const,
      reason: "May need your attention",
    };
  if (/unsubscribe|newsletter|sale|discount|promotion|% off/i.test(text))
    return {
      category: "other" as const,
      relevance: 1 as const,
      reason: "Newsletter or promotion",
    };
  return {
    category: "important" as const,
    relevance: 2 as const,
    reason: "Potential personal correspondence",
  };
}

// The label a row shows; Jev picks from this closed set because it returns
// typed answers rather than generated prose. Keys stay short enough for the
// row's label column, and the criteria carry the detail.
const reasonCriteria = {
  "Needs a reply": "Someone is waiting on an answer from me",
  "Action needed": "I have to do something: pay, confirm, review or sign",
  "Security alert": "A sign-in, password, code or account warning",
  Receipt: "A payment, order, invoice or subscription receipt",
  Scheduling: "A meeting, invitation or calendar change",
  Newsletter: "A digest, newsletter or product announcement",
  Notification: "An automated status or activity update",
  Promotion: "A sale, discount or marketing offer",
};
const scoreAnswer = z.object({ type: z.literal("score"), score: z.number() });
const choiceAnswer = z.object({
  type: z.literal("choice"),
  choice: z.string(),
});
const systemOne = z.object({
  model: z.string(),
  answers: z.record(
    z.string(),
    z.discriminatedUnion("type", [scoreAnswer, choiceAnswer]),
  ),
});
// Every System One style provider takes the same body and returns the same
// answers, so one client reaches all of them: only host, model and key differ.
function jevTarget() {
  const provider = jevProviders[jevProviderOf(process.env.TYPESAFE_PROVIDER)];
  const endpoint = process.env.TYPESAFE_ENDPOINT?.trim() || provider.endpoint;
  let url: URL;
  try { url = new URL(endpoint); }
  catch { throw new SortingUnavailable("The decision model endpoint must be a valid HTTPS URL."); }
  const local = ["localhost", "127.0.0.1", "[::1]"].includes(url.hostname);
  if (url.username || url.password || url.hash || (url.protocol !== "https:" && !(url.protocol === "http:" && local)))
    throw new SortingUnavailable("The decision model endpoint requires HTTPS, except on loopback.");
  return {
    endpoint,
    model: process.env.TYPESAFE_MODEL?.trim() || provider.model,
  };
}
type JevQuestion = { type: "choice"; instructions: string; criteria: Record<string, string> }
  | { type: "score"; instructions: string; criteria: string[] };
class UnexpectedJevAnswer extends Error {}

// Only the sender, subject and short preview go to the configured sorter.
export function jevMailInput(mail: RuleMail): string {
  return [
    `From: ${mail.address}`, `Subject: ${mail.subject.slice(0, 300)}`, "", mail.preview.slice(0, 220),
  ].join("\n");
}

// Jev judges one state against a map of typed questions and never writes prose.
export async function askJev(mail: RuleMail, questions: Record<string, JevQuestion>, signal?: AbortSignal) {
  const target = jevTarget();
  const timeout = AbortSignal.timeout(20000);
  const response = await fetch(target.endpoint, {
    method: "POST",
    redirect: "error",
    signal: signal ? AbortSignal.any([signal, timeout]) : timeout,
    headers: {
      Authorization: `Bearer ${process.env.TYPESAFE_API_KEY}`,
      "Content-Type": "application/json",
    },
    body: JSON.stringify({
      model: target.model,
      state: jevMailInput(mail),
      questions,
    }),
  });
  if (!response.ok) {
    const detail =
      response.status === 401
        ? "Jev rejected the API key. Check it under Settings, Connection."
        : `Jev could not sort mail (HTTP ${response.status}).`;
    throw new SortingUnavailable(detail);
  }
  return systemOne.parse(await response.json()).answers;
}

/** Classify a message for the existing category, relevance and reason. */
async function classifyWithJev(mail: RuleMail): Promise<Sorting> {
  try {
    const answers = await askJev(mail, {
        category: {
          type: "choice",
          instructions:
            "Does this email want something from me, or is it automated mail I can scan later?",
          criteria: {
            important:
              "Human correspondence, or mail asking me for a decision, a reply or an action",
            other:
              "Automated mail: notifications, newsletters, promotions, receipts or confirmations",
          },
        },
        relevance: {
          type: "score",
          instructions:
            "How much does this email deserve my attention today?",
          criteria: [
            "Bulk or promotional mail with nothing for me to do",
            "A routine update or notification I should be aware of",
            "Mail needing my attention, a decision or a reply soon",
          ],
        },
        reason: {
          type: "choice",
          instructions: "What is this email, in the shortest useful phrase?",
          criteria: reasonCriteria,
        },
    });
    const category = answers.category;
    const relevance = answers.relevance;
    const reason = answers.reason;
    if (
      category?.type !== "choice" ||
      relevance?.type !== "score" ||
      reason?.type !== "choice"
    )
      throw new UnexpectedJevAnswer("Unexpected answer types.");
    return classification.parse({
      category: category.choice,
      // A three-level rubric scores 0-2; a fractional score rounds to a level.
      relevance: Math.min(
        3,
        Math.max(1, Math.round(relevance.score) + 1),
      ),
      reason:
        reason.choice in reasonCriteria
          ? reason.choice
          : "Potential correspondence",
    });
  } catch (error) {
    if (!(error instanceof z.ZodError) && !(error instanceof SyntaxError) && !(error instanceof UnexpectedJevAnswer)) throw error;
    throw new SortingUnavailable(
      "Jev returned an answer this app could not read. Mail was synced using local sorting.",
    );
  }
}

export async function classify(
  mail: RuleMail,
  rules: Rule[],
) {
  if (matchingRule(mail, rules))
    return sortMail(mail, rules);
  if (process.env.TYPESAFE_API_KEY) return classifyWithJev(mail);
  return sortMail(mail, rules);
}

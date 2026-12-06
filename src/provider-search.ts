import { providerSearchPlan } from "../shared/mail-search";
import type { ProviderSearchResult } from "../shared/types";

// IMAP SEARCH has no attachment key, so these queries leave nothing to send.
export function imapAttachmentOnly(query: string): boolean {
  const plan = providerSearchPlan(query);
  return !("error" in plan) && plan.terms.length > 0 && plan.terms.every((term) => term.kind === "attachment" || term.kind === "filename");
}

// One line naming what the provider actually searched and what it found.
// Cached results stay labelled "Cached"; this describes only the provider run.
export function providerSearchCoverage(result: ProviderSearchResult): string {
  const mailboxes = { archive: "Archive", all: "All Mail", sent: "Sent" } as const;
  const label = result.source === "gmail" ? "Gmail search"
    : result.mailboxes?.length ? `IMAP search of ${result.mailboxes.map((mailbox) => mailboxes[mailbox]).join(" and ")}`
    : "IMAP search";
  // UTC days, the same calendar the before: and after: operators use.
  const day = (at: number) => new Date(at).toISOString().slice(0, 10);
  const dates = !result.dates ? "" : day(result.dates.oldest) === day(result.dates.newest) ? `, dated ${day(result.dates.oldest)}`
    : `, dated ${day(result.dates.oldest)} to ${day(result.dates.newest)}`;
  const coverage = result.examined === 0 && result.complete ? `${label}: no matches.`
    : result.complete ? `${label}: all ${result.examined} ${result.examined === 1 ? "match" : "matches"}, ${result.imported} new${dates}.`
    : `${label}, first ${result.examined} matches, ${result.imported} new${dates}. More remain on the server.`;
  return result.narrowed.length ? `${coverage} Applied after import: ${result.narrowed.join(", ")}.` : coverage;
}

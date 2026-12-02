import type { InboxTab } from "./inbox-tabs";

export type AutoLabelDefinition = {
  accountId: string;
  name: string;
  match: { kind: "filter"; query: string } | { kind: "ai"; prompt: string };
  tab: InboxTab | null;
};

export type AutoLabel = AutoLabelDefinition & { id: string; revision: string; createdAt: number };
export type AutoLabelMatch = Pick<AutoLabel, "id" | "tab" | "createdAt">;
export type AutoLabelPreview = {
  token: string;
  examined: number;
  matches: { id: string; subject: string }[];
};

export const autoLabelPreviewLimit = 10;

import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import path from "node:path";

// This process serves only a new, encrypted synthetic mailbox through the real mail API.
const directory = process.env.EMC2_PROTOTYPE_RUN;
assert(directory && path.isAbsolute(directory));
assert(/^[a-f0-9]{64}$/.test(process.env.MAIL_DESKTOP_TOKEN ?? ""));
assert(Buffer.from(process.env.MAIL_DATA_KEY ?? "", "base64").length === 32);
const mailbox = path.join(directory, "mail");
mkdirSync(mailbox);
process.env.MAIL_DATA_DIR = mailbox;
process.env.MAIL_CONFIG_PATH = path.join(directory, "absent.env");
process.env.MAIL_STATIC_DIR = path.resolve("dist");

const { put, transaction, closeStore } = await import("../../legacy/electron/server/store.ts");
const { startServer, setOutboxOnlineCheck } = await import("../../legacy/electron/server/index.ts");
const { quietImapWatch, quietGmailRevision } = await import("../../legacy/electron/server/imap-watch-fixture.ts");
const count = 5_000;
const senders = ["Dispatch", "Studio North", "Accounts", "Field Notes", "Design Review", "Office"];
const subjects = ["November workspace summary", "Timeline for the revised handoff", "Invoice ready for review",
  "Notes from the morning call", "Three items for Thursday", "Updated schedule for next week"];
const preview = "Here is the latest status, the items to review, and the follow-up dates.";
const html = [
  "<h2>Workspace summary</h2>",
  "<p>Here is the latest <strong>project status</strong> and the work due this week.</p>",
  "<table><thead><tr><th>Item</th><th>Owner</th><th>Due</th></tr></thead><tbody>",
  "<tr><td>Review the draft</td><td>Studio North</td><td>Tuesday</td></tr>",
  "<tr><td>Confirm the timeline</td><td>Dispatch</td><td>Thursday</td></tr>",
  "<tr><td>Check the handoff</td><td>Design Review</td><td>Friday</td></tr>",
  "</tbody></table>",
  "<h3>Before Friday</h3><ul><li>Review the latest draft and collect feedback.</li>",
  "<li>Confirm that everyone can access the handoff notes.</li></ul>",
  "<p>We'll send the final summary after Friday's review.</p>",
].join("");
const body = "Workspace summary\n\nHere is the latest project status and the work due this week.\n\n" +
  "Review the draft: Studio North, Tuesday.\nConfirm the timeline: Dispatch, Thursday.\n" +
  "Check the handoff: Design Review, Friday.\n\nBefore Friday, review the latest draft, collect feedback, " +
  "and confirm that everyone can access the handoff notes.";

transaction(() => {
  for (let account = 0; account < 4; account++) {
    const id = "account-" + account;
    put("account", id, { id, email: id + "@example.test", name: ["Studio", "Personal", "Operations", "Projects"][account],
      provider: "imap", credentials: {} });
  }
  for (let index = 0; index < count; index++) {
    const id = "mail-" + index;
    const accountId = "account-" + index % 4;
    const sender = index % senders.length;
    put("mail", id, {
      id, remoteId: String(index), accountId, sender: senders[sender],
      address: "sender-" + index % 250 + "@example.test", to: accountId + "@example.test",
      subject: index === 0 ? subjects[0] : subjects[sender] + " · " + index,
      date: Date.UTC(2026, 10, 30, 12) - index * 60_000, preview, body, html,
      direction: "received", unread: index % 3 === 1, archived: false, snoozedUntil: null,
      category: "important", relevance: index % 3 === 0 ? 3 : 2, labelIds: ["CATEGORY_PERSONAL"], reason: "",
    });
  }
});
setOutboxOnlineCheck(() => false);
const server = await startServer(0, undefined, undefined, undefined, quietImapWatch, quietGmailRevision);
const listeners = server.listeners("request");
assert.equal(listeners.length, 1);
server.removeListener("request", listeners[0]);
server.on("request", (request, response) => {
  // Block all writes, remote image/logo fetching, provider operations, and OAuth.
  const route = new URL(request.url, "http://127.0.0.1").pathname;
  const mailRead = /^\/api\/(?:bootstrap|state|workspace|compose-preferences|privacy-words|messages\/mail-\d+\/body)$/.test(route);
  const asset = route === "/" || route === "/favicon.svg" || /^\/(assets|brand)\/[\w./-]+$/.test(route);
  if (request.method !== "GET" || !(mailRead || asset)) {
    response.writeHead(403, { "Content-Type": "application/json" });
    return response.end('{"error":"Unavailable in the synthetic inbox"}');
  }
  return listeners[0](request, response);
});
process.send({ port: server.address().port, messages: count });
process.on("disconnect", () => {
  server.closeAllConnections();
  server.close(() => {
    closeStore();
    process.exit(0);
  });
});

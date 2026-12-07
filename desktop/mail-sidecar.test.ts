import assert from "node:assert/strict";
import test from "node:test";
import { readMailSidecarEvents } from "./mail-sidecar.js";

test("Rust sidecar events dispatch the desktop callbacks across stream chunks", async () => {
  const message = { id: "synthetic", sender: "Sender", subject: "Subject", preview: "Synthetic preview" };
  const wire = [
    ": comment\r\nevent: ready\r\ndata: null\r\n\r\nevent: mail-",
    "changed\ndata: null\n\nevent: new-mail\ndata: ",
    JSON.stringify([message]),
    "\n\nevent: oauth\ndata: null\n\nevent: oauth\ndata: \"Synthetic failure\"\n\n",
  ];
  const received: unknown[] = [];
  const stream = new ReadableStream<Uint8Array>({
    start(controller) {
      const encoder = new TextEncoder();
      for (const chunk of wire) controller.enqueue(encoder.encode(chunk));
      controller.close();
    },
  });
  await readMailSidecarEvents(stream, {
    changed: () => received.push("changed"),
    arrived: (messages) => received.push(messages),
    oauth: (error) => received.push(error),
  });
  assert.deepEqual(received, ["changed", [message], null, "Synthetic failure"]);
});

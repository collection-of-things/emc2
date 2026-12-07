import assert from "node:assert/strict";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { readMailSidecarEvents, startMailSidecar } from "./mail-sidecar.js";

test("Rust startup never sends a desktop token before the child confirms the bind", { skip: process.platform === "win32" }, async () => {
  const profile = await mkdtemp(path.join(tmpdir(), "emc2-sidecar-bind-"));
  const executable = path.join(profile, "synthetic-sidecar");
  await writeFile(executable, '#!/bin/sh\nexec "$SYNTHETIC_NODE" -e "setTimeout(() => {}, 750)"\n', { mode: 0o700 });
  let received = 0;
  const competitor = createServer((request, response) => {
    if (request.headers["x-desktop-token"]) received++;
    response.end(request.url === "/api/bootstrap" ? '{"csrf":"synthetic"}' : "");
  });
  let sidecar: Awaited<ReturnType<typeof startMailSidecar>> | undefined;
  try {
    await new Promise<void>((resolve) => competitor.listen(0, "127.0.0.1", resolve));
    const address = competitor.address();
    assert.ok(address && typeof address !== "string");
    await assert.rejects(async () => {
      sidecar = await startMailSidecar(
        executable, `http://127.0.0.1:${address.port}`, "synthetic-token",
        { ...process.env, SYNTHETIC_NODE: process.execPath },
        { changed() {}, arrived() {}, oauth() {} },
      );
    });
    assert.equal(received, 0);
  } finally {
    await sidecar?.close();
    await new Promise<void>((resolve) => {
      competitor.close(() => resolve());
      competitor.closeAllConnections();
    });
    await rm(profile, { recursive: true, force: true });
  }
});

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

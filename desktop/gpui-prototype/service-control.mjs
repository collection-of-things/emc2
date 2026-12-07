import { once } from "node:events";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";

export function pipeControl() {
  const input = createInterface({ input: process.stdin });
  const stop = once(input, "close");
  const key = Promise.race([once(input, "line").then(([line]) => line), stop]);
  return {
    key,
    stop,
    ready(server) {
      input.on("line", line => {
        const match = /^(SESSION|REVOKE) ([a-f0-9]{64})$/.exec(line);
        if (match) {
          process.env.MAIL_DESKTOP_TOKEN = match[2];
          if (match[1] === "SESSION") process.stdout.write("PROFILE_SESSION\n");
        }
      });
      const { address, port } = server.address();
      process.stdout.write(`PROFILE_READY ${JSON.stringify({ address, port })}\n`);
    },
  };
}

export async function waitForTrayStop(stop, { syncMail }) {
  const timer = setInterval(() => {
    void syncMail()
      .then(({ errors }) => {
        for (const error of errors) console.error(error);
      })
      .catch(error => console.error(error));
  }, 300_000);
  try {
    await stop;
  } finally {
    clearInterval(timer);
  }
}

export async function drainService({ holdPendingOutbox, quiesceMail }) {
  holdPendingOutbox();
  for (;;) {
    try {
      await quiesceMail(30_000);
      return;
    } catch {
      await delay(1_000);
    }
  }
}

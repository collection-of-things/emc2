import { spawn } from "node:child_process";
import { setTimeout as delay } from "node:timers/promises";
import type { NotificationMail } from "../shared/notifications.js";

type DesktopEvents = {
  changed: () => void;
  arrived: (messages: NotificationMail[]) => void;
  oauth: (error: string | null) => void;
};

export async function readMailSidecarEvents(body: ReadableStream<Uint8Array>, events: DesktopEvents) {
  const reader = body.getReader();
  const decoder = new TextDecoder();
  let pending = "";
  let name = "";
  let data = "";
  try {
    for (;;) {
      const next = await reader.read();
      if (next.done) return;
      pending += decoder.decode(next.value, { stream: true });
      for (let nl = pending.indexOf("\n"); nl !== -1; nl = pending.indexOf("\n")) {
        const line = pending.slice(0, nl).replace(/\r$/, "");
        pending = pending.slice(nl + 1);
        if (line.startsWith("event:")) name = line.slice(6).trim();
        else if (line.startsWith("data:")) data += line.slice(5).trimStart() + "\n";
        else if (!line) {
          const value: unknown = data ? JSON.parse(data) : null;
          if (name === "mail-changed") events.changed();
          else if (name === "oauth" && (value === null || typeof value === "string")) events.oauth(value);
          else if (name === "new-mail" && Array.isArray(value)) events.arrived(value as NotificationMail[]);
          name = data = "";
        }
      }
    }
  } finally {
    await reader.cancel().catch(() => {});
    reader.releaseLock();
  }
}

export async function startMailSidecar(
  executable: string, origin: string, token: string, env: NodeJS.ProcessEnv, events: DesktopEvents,
) {
  const child = spawn(executable, [], { env, stdio: ["pipe", "ignore", "ignore"], windowsHide: true });
  let stopped = false;
  const closed = new Promise<void>((resolve) => child.once("close", () => { stopped = true; resolve(); }));
  child.on("error", () => { stopped = true; });
  child.stdin.on("error", () => {});
  const subscription = new AbortController();
  const close = () => {
    subscription.abort();
    child.stdin.end();
    const timer = setTimeout(() => { child.kill("SIGKILL"); }, 3000);
    return closed.finally(() => clearTimeout(timer));
  };
  const request = async (path: string, timeout: number, csrf?: string) => {
    const response = await fetch(new URL(path, origin), {
      method: csrf === undefined ? "GET" : "POST",
      headers: { "X-Desktop-Token": token, ...(csrf === undefined ? {} : { "X-CSRF-Token": csrf }) },
      signal: AbortSignal.timeout(timeout),
      redirect: "error",
    });
    if (!response.ok) throw new Error("The Rust mail service did not accept the request.");
    return response.json();
  };
  try {
    const deadline = Date.now() + 15000;
    let csrf: string | undefined;
    while (!stopped && Date.now() < deadline) {
      const result = await request("/api/bootstrap", 500).catch(() => undefined);
      if (!stopped && typeof result?.csrf === "string" && result.csrf) { csrf = result.csrf; break; }
      await delay(50);
    }
    if (!csrf) throw new Error("The Rust mail service could not start.");
    const connect = () => fetch(new URL("/api/desktop/events", origin), {
      headers: { "X-Desktop-Token": token, Accept: "text/event-stream" },
      signal: subscription.signal,
      redirect: "error",
    });
    const eventDeadline = setTimeout(() => subscription.abort(), 5000);
    const response = await connect().finally(() => clearTimeout(eventDeadline));
    if (!response.ok || !response.body) throw new Error("The Rust mail service could not subscribe to desktop events.");
    const body = response.body;
    void (async () => {
      await readMailSidecarEvents(body, events).catch(() => {});
      while (!stopped && !subscription.signal.aborted) {
        await delay(1000);
        if (stopped || subscription.signal.aborted) return;
        const next = await connect().catch(() => undefined);
        if (next?.ok && next.body) await readMailSidecarEvents(next.body, events).catch(() => {});
        else await next?.body?.cancel().catch(() => {});
      }
    })();
    const mutation = (path: string, timeout: number) => request(path, timeout, csrf);
    return {
      close,
      holdPendingOutbox: async (): Promise<number> => (await mutation("/api/lifecycle/hold", 5000)).pending,
      quiesceMail: async (timeout: number) => { await mutation("/api/lifecycle/drain", timeout + 2000); },
      resumeMail: () => { void mutation("/api/lifecycle/resume", 5000).catch(() => {
        if (!stopped) console.error("The Rust mail service could not resume.");
      }); },
      syncMail: (): Promise<{ errors: string[] }> => mutation("/api/sync", 300000),
    };
  } catch (error) {
    child.kill();
    await close();
    throw error;
  }
}

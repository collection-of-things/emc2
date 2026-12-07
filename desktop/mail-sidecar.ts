import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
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
  online: () => boolean = () => false,
) {
  const child = spawn(executable, [], { env, stdio: ["pipe", "ignore", "pipe"], windowsHide: true });
  const subscription = new AbortController();
  let stopped = false;
  let onlineTimer: NodeJS.Timeout | undefined;
  const stop = () => { stopped = true; subscription.abort(); clearInterval(onlineTimer); };
  const isAlive = () => !stopped && child.exitCode === null && child.signalCode === null;
  const closed = new Promise<void>((resolve) => child.once("close", () => { stop(); resolve(); }));
  child.once("exit", stop);
  child.on("error", stop);
  child.stdin.on("error", () => {});
  const close = () => {
    subscription.abort();
    clearInterval(onlineTimer);
    child.stdin.end();
    const timer = setTimeout(() => { child.kill("SIGKILL"); }, 3000);
    return closed.finally(() => clearTimeout(timer));
  };
  const request = async (path: string, timeout: number, csrf?: string) => {
    if (!isAlive()) throw new Error("The Rust mail service has stopped.");
    const response = await fetch(new URL(path, origin), {
      method: csrf === undefined ? "GET" : "POST",
      headers: { "X-Desktop-Token": token, ...(csrf === undefined ? {} : { "X-CSRF-Token": csrf }) },
      signal: AbortSignal.any([subscription.signal, AbortSignal.timeout(timeout)]),
      redirect: "error",
    });
    if (!response.ok) throw new Error("The Rust mail service did not accept the request.");
    return response.json();
  };
  try {
    let previous: boolean | undefined;
    const reportOnline = () => {
      const current = online();
      if (isAlive() && current !== previous) {
        previous = current;
        child.stdin.write(current ? "1" : "0");
      }
    };
    reportOnline();
    onlineTimer = setInterval(reportOnline, 250);
    onlineTimer.unref();
    const deadline = Date.now() + 15000;
    const lines = createInterface({
      input: child.stderr,
      signal: AbortSignal.any([subscription.signal, AbortSignal.timeout(15000)]),
    });
    let listening = false;
    try {
      for await (const line of lines) {
        if (line.trim() === `Server running at \`${origin}\`. Press Ctrl+C to stop.`) {
          listening = true;
          break;
        }
      }
    } finally {
      lines.close();
      child.stderr.resume();
    }
    if (!listening || !isAlive()) throw new Error("The Rust mail service could not bind to its desktop address.");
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
      closed,
      isAlive,
      holdPendingOutbox: async (quit = false): Promise<number> =>
        (await mutation(quit ? "/api/lifecycle/hold?quit=1" : "/api/lifecycle/hold", 5000)).pending,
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

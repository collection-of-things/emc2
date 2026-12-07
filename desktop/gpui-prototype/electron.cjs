const assert = require("node:assert/strict");
const { watch } = require("node:fs");
const path = require("node:path");
const { app, BrowserWindow } = require("electron");

// Host the production renderer in a sandboxed benchmark window and report readiness.
const run = process.env.EMC2_PROTOTYPE_RUN;
const port = Number(process.env.EMC2_PROTOTYPE_PORT);
const token = process.env.MAIL_DESKTOP_TOKEN;
assert(run && path.isAbsolute(run) && port > 0 && port < 65536 && /^[a-f0-9]{64}$/.test(token));
app.setPath("userData", path.join(run, "electron"));
app.setPath("sessionData", path.join(run, "electron"));

// Observe the rendered list and formatted table using the app's existing markup.
function readView() {
  const inbox = [...document.querySelectorAll('nav[aria-label="Mail views"] > button')]
    .find((button) => /^Inbox\d*$/.test(button.textContent.trim()));
  if (inbox && inbox.getAttribute("aria-current") !== "page") inbox.click();
  const first = document.querySelector('[data-mail-id="mail-0"]');
  const primary = document.querySelector('button[data-tab="primary"].active, .inbox-category-picker option:checked[value="primary"]');
  const frame = document.querySelector(".formatted-mail-frame");
  const formatted = document.querySelector(".formatted-mail table") ||
    frame?.shadowRoot?.querySelector(".formatted-mail table");
  return {
    inbox: !!first && primary?.textContent.includes("1667"),
    reader: !!formatted && formatted.rows.length === 4 && document.body.textContent.includes("November workspace summary"),
    size: [innerWidth, innerHeight],
    diagnostic: {
      first: !!first,
      selectedView: primary?.textContent,
      rows: document.querySelectorAll("[data-mail-id]").length,
      text: document.body.textContent.slice(0, 500),
    },
  };
}

app.whenReady().then(async () => {
  const origin = "http://127.0.0.1:" + port;
  const window = new BrowserWindow({
    title: "Emc² Electron Inbox Benchmark",
    width: Number(process.env.EMC2_PROTOTYPE_WIDTH || 1440),
    height: Number(process.env.EMC2_PROTOTYPE_HEIGHT || 900),
    useContentSize: true,
    show: false,
    backgroundColor: "#0c0c0e",
    webPreferences: { preload: path.join(__dirname, "electron-preload.cjs"),
      sandbox: true, contextIsolation: true, nodeIntegration: false },
  });
  const session = window.webContents.session;
  session.webRequest.onBeforeRequest((request, callback) => {
    callback({ cancel: new URL(request.url).origin !== origin });
  });
  session.webRequest.onBeforeSendHeaders({ urls: [origin + "/api/*"] }, (details, callback) => {
    callback({ requestHeaders: { ...details.requestHeaders, "X-Desktop-Token": token } });
  });
  session.setPermissionRequestHandler((_contents, _permission, callback) => callback(false));
  session.setPermissionCheckHandler(() => false);
  window.webContents.setWindowOpenHandler(() => ({ action: "deny" }));
  window.webContents.on("console-message", (event) => {
    if (event.level === "error") process.stderr.write("RENDERER " + event.message + "\n");
  });
  window.webContents.on("will-navigate", (event) => event.preventDefault());
  await window.loadURL(origin);
  window.setTitle("Emc² Electron Inbox Benchmark");
  window.show();
  window.webContents.focus();

  let phase = "inbox";
  let observer;
  let observed = 0;
  // Stop readiness polling before memory is sampled.
  const observe = () => { observer = setInterval(async () => {
    try {
      const view = await window.webContents.executeJavaScript("(" + readView.toString() + ")()");
      if (++observed === 20 || observed === 50)
        process.stderr.write("VIEW " + JSON.stringify(view) + "\n");
      if (phase === "inbox" && view.inbox) {
        clearInterval(observer);
        observer = undefined;
        phase = "reader";
        process.stderr.write("INBOX_READY 5000 5000 " + view.size.join(" ") + "\n");
      } else if (phase === "reader" && view.reader) {
        clearInterval(observer);
        observer = undefined;
        phase = "done";
        process.stderr.write("READER_READY mail-0 true\n");
      }
    } catch (error) {
      if (!window.isDestroyed()) process.stderr.write("INBOX_ERROR " + error.message + "\n");
    }
  }, 150); };
  observe();
  if (process.env.EMC2_PROTOTYPE_AUTOMATED === "1") {
    // The benchmark opens the exact test message without relying on system focus.
    window.webContents.on("before-input-event", (event) => event.preventDefault());
    window.webContents.on("before-mouse-event", (event) => event.preventDefault());
    const trigger = watch(run, async (_event, file) => {
      if (file !== "open-reader") return;
      trigger.close();
      try {
        await window.webContents.executeJavaScript(
          'document.querySelector("#mail-mail-0").dispatchEvent(new MouseEvent("dblclick", { bubbles: true }))',
        );
        observe();
      } catch (error) {
        process.stderr.write("READER_ERROR " + error.message + "\n");
      }
    });
    window.once("closed", () => trigger.close());
    return;
  }
  window.webContents.on("before-input-event", (_event, input) => {
    if (phase === "reader" && !observer && input.type === "keyDown" && input.key === "Enter") observe();
  });
  window.on("closed", () => clearInterval(observer));
}).catch((error) => {
  process.stderr.write("INBOX_ERROR " + error.message + "\n");
  app.exit(1);
});
app.on("window-all-closed", () => app.quit());

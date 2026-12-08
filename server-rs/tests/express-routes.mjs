import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { METHODS } from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import { randomBytes } from "node:crypto";
import express from "express";

const profile = mkdtempSync(path.join(tmpdir(), "emc2-route-inventory-"));
process.env.MAIL_DATA_DIR = profile;
process.env.MAIL_DATA_KEY = randomBytes(32).toString("base64");
process.env.MAIL_DESKTOP_TOKEN = randomBytes(32).toString("hex");
process.env.MAIL_CONFIG_PATH = path.join(profile, "absent.env");
process.env.MAIL_STATIC_DIR = path.join(profile, "absent-assets");

const apps = [];
const mounts = new WeakMap();
const init = express.application.init;
express.application.init = function () {
  init.call(this);
  apps.push(this);
};
const use = express.Router.prototype.use;
express.Router.prototype.use = function (prefix, ...handlers) {
  const before = this.stack.length;
  const result = use.call(this, prefix, ...handlers);
  for (const layer of this.stack.slice(before)) {
    if (!Array.isArray(layer.handle.stack)) continue;
    const paths = typeof prefix === "function" || typeof prefix.flat?.(Infinity)?.[0] === "function"
      ? ["/"]
      : [prefix].flat(Infinity);
    assert.ok(paths.every(value => typeof value === "string"), "Unsupported Express router mount");
    mounts.set(layer, paths);
  }
  return result;
};

const join = (prefix, uri) => `${prefix.replace(/\/$/, "")}/${uri.replace(/^\//, "")}`.replace(/\/$/, "") || "/";
const routes = new Set();
function enumerate(stack, prefix) {
  for (const layer of stack) {
    if (layer.route) {
      const registered = Object.keys(layer.route.methods).map(method => method.toUpperCase());
      const methods = registered.includes("_ALL") || METHODS.every(method => registered.includes(method))
        ? ["ANY"]
        : registered;
      for (const uri of [layer.route.path].flat(Infinity)) {
        assert.equal(typeof uri, "string", "Unsupported Express route path");
        for (const method of methods) routes.add(`${method} ${join(prefix, uri)}`);
      }
    } else if (Array.isArray(layer.handle.stack)) {
      for (const mount of mounts.get(layer)) enumerate(layer.handle.stack, join(prefix, mount));
    }
  }
}

try {
  await import("../../legacy/electron/server/index.ts");
  assert.equal(apps.length, 1);
  enumerate(apps[0].router.stack, "/");
  assert.ok(routes.has("GET /api/bootstrap"));
  assert.ok(routes.has("POST /api/workspace-backup/import"));
  assert.ok(routes.has("GET /api/accounts/:accountId/drafts/:id"));
  assert.ok(routes.has("ANY /mcp"));
  console.log(JSON.stringify([...routes].sort()));
} finally {
  express.application.init = init;
  express.Router.prototype.use = use;
  const { closeStore } = await import("../../legacy/electron/server/store.ts");
  closeStore();
  rmSync(profile, { recursive: true, force: true });
}

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { lstat, readFile } from "node:fs/promises";
import path from "node:path";

const platform = process.argv[2];
assert.ok(platform === "windows-x64" || platform === "linux-x64", "Expected windows-x64 or linux-x64");
const { version } = JSON.parse(await readFile("package.json", "utf8"));
const windows = platform === "windows-x64";
const name = `Emc2-${version}-${windows ? "win-x64.exe" : "linux-x86_64.AppImage"}`;
const manifestName = windows ? "latest.yml" : "latest-linux.yml";
const installer = path.resolve("release", name);
const manifestText = (await readFile(path.resolve("release", manifestName), "utf8")).trim();

let manifestVersion: string;
let manifestPath: string;
let expectedSha512: string;
let expectedSize: number;

if (manifestText.startsWith("{")) {
  const parsed = JSON.parse(manifestText);
  manifestVersion = String(parsed.version ?? "");
  const file = Array.isArray(parsed.files)
    ? parsed.files.find((entry: { url?: string }) => entry?.url === name)
    : undefined;
  assert.ok(file, `Missing file entry for ${name} in ${manifestName}`);
  manifestPath = String(file.url ?? "");
  expectedSha512 = String(file.sha512 ?? "");
  expectedSize = Number(file.size);
} else {
  const lines = manifestText.split(/\r?\n/);
  const field = (key: string): string => {
    const prefix = `${key}:`;
    for (const raw of lines) {
      const line = raw.trim().replace(/^-\s+/, "");
      if (line.startsWith(prefix)) {
        return line.slice(prefix.length).trim().replace(/^['"]|['"]$/g, "");
      }
    }
    assert.fail(`Missing ${key} in ${manifestName}`);
  };
  manifestVersion = field("version");
  manifestPath = field("path");
  expectedSha512 = field("sha512");
  expectedSize = Number(field("size"));
}

assert.ok(Number.isSafeInteger(expectedSize) && expectedSize > 0, `Invalid size in ${manifestName}`);
assert.equal(manifestVersion, version, `Manifest version ${manifestVersion} != package version ${version}`);
assert.equal(manifestPath, name, `Manifest path ${manifestPath} != ${name}`);

const stat = await lstat(installer);
assert.equal(stat.size, expectedSize, `Installer size ${stat.size} != manifest size ${expectedSize}`);

const hash = createHash("sha512");
for await (const chunk of createReadStream(installer)) {
  hash.update(chunk);
}
const actualSha512 = hash.digest("base64");
assert.equal(actualSha512, expectedSha512, `Installer SHA512 mismatch for ${name}`);

console.log(`PASS: ${name} matches updater version, architecture, size and SHA512`);

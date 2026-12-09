import { execFileSync } from "node:child_process";
import { copyFileSync } from "node:fs";
import { build } from "esbuild";

const targets = {
  "linux-x64": "x86_64-unknown-linux-gnu",
  "linux-arm64": "aarch64-unknown-linux-gnu",
  "darwin-x64": "x86_64-apple-darwin",
  "darwin-arm64": "aarch64-apple-darwin",
  "win32-x64": "x86_64-pc-windows-msvc",
  "win32-arm64": "aarch64-pc-windows-msvc",
};
const target = targets[`${process.platform}-${process.arch}`];
if (!target) throw new Error("No Rust mail service target for this desktop platform.");
const host = /^host: (.*)$/m.exec(execFileSync("rustc", ["-vV"], { encoding: "utf8" }))?.[1]?.trim();
const cross = target !== host;
const binary = process.platform === "win32" ? "emc2-mail-service.exe" : "emc2-mail-service";
const parsedCargoJobs = Number.parseInt(process.env.EMC2_CARGO_JOBS ?? "1", 10);
const cargoJobs = Number.isInteger(parsedCargoJobs) && parsedCargoJobs > 0 ? String(parsedCargoJobs) : "1";
execFileSync("cargo", [
  "build", "--manifest-path", "server-rs/Cargo.toml", "--locked", "--release",
  ...(cross ? ["--target", target] : []), "--target-dir", "server-rs/target", "-j", cargoJobs,
], { stdio: "inherit" });

await build({
  entryPoints: ["legacy/electron/desktop/entry.ts"],
  outfile: ".desktop/main.cjs",
  bundle: true,
  platform: "node",
  format: "cjs",
  target: "node24",
  packages: "external",
});
copyFileSync(`server-rs/target/${cross ? `${target}/` : ""}release/${binary}`, `.desktop/${binary}`);
await build({
  entryPoints: ["legacy/electron/desktop/preload.ts"],
  outfile: ".desktop/preload.cjs",
  bundle: true,
  platform: "node",
  format: "cjs",
  target: "node24",
  external: ["electron"],
});

await build({
  entryPoints: ["legacy/electron/desktop/mac-update-helper.ts"],
  outfile: ".desktop/mac-update-helper.cjs",
  bundle: true,
  platform: "node",
  format: "cjs",
  target: "node24",
});

await build({
  entryPoints: ["legacy/electron/desktop/mac-binary-helper.ts"],
  outfile: ".desktop/mac-binary-replacement.cjs",
  bundle: true,
  platform: "node",
  format: "cjs",
  target: "node24",
});

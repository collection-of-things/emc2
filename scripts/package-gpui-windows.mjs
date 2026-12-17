import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { deflateRawSync } from "node:zlib";

const root = path.resolve(import.meta.dirname, "..");
const WINDOWS_UPDATE_FILES = [
  "Emc2.exe",
  "emc2-gpui-prototype.exe",
  "emc2-mail-service.exe",
  "icon.ico",
];

const CRC32_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let c = i;
    for (let j = 0; j < 8; j++) {
      c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
    }
    table[i] = c >>> 0;
  }
  return table;
})();

function crc32(buffer) {
  let crc = 0xffffffff;
  for (let i = 0; i < buffer.length; i++) {
    crc = CRC32_TABLE[(crc ^ buffer[i]) & 0xff] ^ (crc >>> 8);
  }
  return (crc ^ 0xffffffff) >>> 0;
}

export function gpuiInstallerName(version) {
  if (typeof version !== "string" || !version.trim()) {
    throw new Error("Expected a non-empty version for the Windows GPUI installer.");
  }
  return `Emc2-${version}-win-x64.exe`;
}

export function gpuiUpdateZipName(version) {
  if (typeof version !== "string" || !version.trim()) {
    throw new Error("Expected a non-empty version for the Windows GPUI update archive.");
  }
  return `Emc2-${version}-win-x64.zip`;
}

/** Write a deterministic standard ZIP archive of the staged Windows GPUI bundle for direct in-place updates. */
export function writeWindowsUpdateZip(outDir, {
  version,
  stageDir,
  zipName = gpuiUpdateZipName(version),
}) {
  mkdirSync(outDir, { recursive: true });
  const localParts = [];
  const centralParts = [];
  let offset = 0;

  for (const name of WINDOWS_UPDATE_FILES) {
    const filePath = path.join(stageDir, name);
    if (!existsSync(filePath)) {
      throw new Error(`Missing staged GPUI file for update archive: ${filePath}`);
    }
    const raw = readFileSync(filePath);
    if (raw.length === 0) {
      throw new Error(`Staged GPUI file is empty: ${filePath}`);
    }
    const compressed = deflateRawSync(raw, { level: 6 });
    const nameBytes = Buffer.from(name, "utf8");
    const checksum = crc32(raw);

    const localHeader = Buffer.alloc(30);
    localHeader.writeUInt32LE(0x04034b50, 0);
    localHeader.writeUInt16LE(20, 4); // version needed: 2.0
    localHeader.writeUInt16LE(0x0800, 6); // UTF-8 filename flag
    localHeader.writeUInt16LE(8, 8); // deflate
    localHeader.writeUInt16LE(0, 10); // mod time
    localHeader.writeUInt16LE(0x21, 12); // mod date (1980-01-01)
    localHeader.writeUInt32LE(checksum, 14);
    localHeader.writeUInt32LE(compressed.length, 18);
    localHeader.writeUInt32LE(raw.length, 22);
    localHeader.writeUInt16LE(nameBytes.length, 26);
    localHeader.writeUInt16LE(0, 28);
    localParts.push(localHeader, nameBytes, compressed);

    const centralHeader = Buffer.alloc(46);
    centralHeader.writeUInt32LE(0x02014b50, 0);
    centralHeader.writeUInt16LE(20, 4); // version made by
    centralHeader.writeUInt16LE(20, 6); // version needed
    centralHeader.writeUInt16LE(0x0800, 8); // UTF-8 filename flag
    centralHeader.writeUInt16LE(8, 10); // deflate
    centralHeader.writeUInt16LE(0, 12);
    centralHeader.writeUInt16LE(0x21, 14);
    centralHeader.writeUInt32LE(checksum, 16);
    centralHeader.writeUInt32LE(compressed.length, 20);
    centralHeader.writeUInt32LE(raw.length, 24);
    centralHeader.writeUInt16LE(nameBytes.length, 28);
    centralHeader.writeUInt16LE(0, 30);
    centralHeader.writeUInt16LE(0, 32);
    centralHeader.writeUInt16LE(0, 34);
    centralHeader.writeUInt16LE(0, 36);
    centralHeader.writeUInt32LE(0, 38);
    centralHeader.writeUInt32LE(offset, 42);
    centralParts.push(centralHeader, nameBytes);

    offset += localHeader.length + nameBytes.length + compressed.length;
  }

  const centralDirSize = centralParts.reduce((sum, part) => sum + part.length, 0);
  const endOfCentral = Buffer.alloc(22);
  endOfCentral.writeUInt32LE(0x06054b50, 0);
  endOfCentral.writeUInt16LE(0, 4);
  endOfCentral.writeUInt16LE(0, 6);
  endOfCentral.writeUInt16LE(WINDOWS_UPDATE_FILES.length, 8);
  endOfCentral.writeUInt16LE(WINDOWS_UPDATE_FILES.length, 10);
  endOfCentral.writeUInt32LE(centralDirSize, 12);
  endOfCentral.writeUInt32LE(offset, 16);
  endOfCentral.writeUInt16LE(0, 20);

  const zipPath = path.join(outDir, zipName);
  const archive = Buffer.concat([...localParts, ...centralParts, endOfCentral]);
  writeFileSync(zipPath, archive);
  return { zipPath, size: archive.length };
}

export function findMakensis({
  env = process.env,
  exists = existsSync,
  readdir = readdirSync,
  probe = (cmd) => spawnSync(cmd, ["/VERSION"], { stdio: "ignore", windowsHide: true }).status === 0,
} = {}) {
  const candidates = [];
  if (env.MAKENSIS) candidates.push(env.MAKENSIS);
  candidates.push(
    "C:\\Program Files (x86)\\NSIS\\makensis.exe",
    "C:\\Program Files\\NSIS\\makensis.exe",
  );
  if (env.LOCALAPPDATA) {
    const cacheRoot = path.win32.join(env.LOCALAPPDATA, "electron-builder", "Cache", "nsis");
    if (exists(cacheRoot)) {
      const dirs = readdir(cacheRoot)
        .filter((name) => name.startsWith("nsis-"))
        .sort()
        .reverse();
      for (const dir of dirs) {
        candidates.push(
          path.win32.join(cacheRoot, dir, "Bin", "makensis.exe"),
          path.win32.join(cacheRoot, dir, "makensis.exe"),
        );
      }
    }
  }
  for (const candidate of candidates) {
    if (exists(candidate)) return candidate;
  }
  if (probe("makensis")) return "makensis";
  throw new Error("Could not find makensis.exe. Install NSIS (makensis) on Windows.");
}

export function stageGpuiBundle(stageDir, { tray, frontend, service, icon }) {
  mkdirSync(stageDir, { recursive: true });
  const files = [
    [tray, "Emc2.exe"],
    [frontend, "emc2-gpui-prototype.exe"],
    [service, "emc2-mail-service.exe"],
    [icon, "icon.ico"],
  ];
  for (const [source, destination] of files) {
    if (!existsSync(source)) {
      throw new Error(`Missing GPUI package input: ${source}`);
    }
    copyFileSync(source, path.join(stageDir, destination));
  }
  return files.map(([, destination]) => path.join(stageDir, destination));
}

export function writeWindowsManifest(outDir, {
  version,
  installerName = gpuiInstallerName(version),
  installerPath = path.join(outDir, installerName),
  releaseDate = new Date().toISOString(),
}) {
  const bytes = readFileSync(installerPath);
  if (bytes.length === 0) {
    throw new Error(`GPUI installer is empty: ${installerPath}`);
  }
  const sha512 = createHash("sha512").update(bytes).digest("base64");
  const size = bytes.length;
  const manifest = [
    `version: ${version}`,
    "files:",
    `  - url: ${installerName}`,
    `    sha512: ${sha512}`,
    `    size: ${size}`,
    `path: ${installerName}`,
    `sha512: ${sha512}`,
    `releaseDate: '${releaseDate}'`,
    "",
  ].join("\n");
  const manifestPath = path.join(outDir, "latest.yml");
  writeFileSync(manifestPath, manifest, "utf8");
  return { manifestPath, sha512, size };
}

export function nsisInstallerArgs({ version, stageDir, outFile, iconPath, installerScript }) {
  return [
    "/NOCD",
    "/INPUTCHARSET", "UTF8",
    `/DVERSION=${version}`,
    `/DSTAGE_DIR=${stageDir}`,
    `/DOUTFILE=${outFile}`,
    `/DICON_PATH=${iconPath}`,
    installerScript,
  ];
}

export function packageGpuiWindows({
  repoRoot = root,
  outDir = path.join(root, "release"),
} = {}) {
  if (process.platform !== "win32" || process.arch !== "x64") {
    throw new Error("GPUI installer packaging currently supports Windows x64 only.");
  }
  const { version } = JSON.parse(readFileSync(path.join(repoRoot, "package.json"), "utf8"));
  const target = "x86_64-pc-windows-msvc";
  const host = /^host: (.*)$/m.exec(execFileSync("rustc", ["-vV"], { encoding: "utf8" }))?.[1]?.trim();
  const cross = target !== host;
  const manifestPath = path.join(repoRoot, "desktop", "gpui-prototype", "Cargo.toml");
  const targetDir = path.join(repoRoot, "desktop", "gpui-prototype", "target");
  execFileSync("cargo", [
    "build", "--manifest-path", manifestPath, "--locked", "--release",
    ...(cross ? ["--target", target] : []), "--target-dir", targetDir, "-j", "4",
  ], { cwd: repoRoot, stdio: "inherit" });

  const serverManifestPath = path.join(repoRoot, "server-rs", "Cargo.toml");
  const serverTargetDir = path.join(repoRoot, "server-rs", "target");
  execFileSync("cargo", [
    "build", "--manifest-path", serverManifestPath, "--locked", "--release",
    ...(cross ? ["--target", target] : []), "--target-dir", serverTargetDir, "-j", "4",
  ], { cwd: repoRoot, stdio: "inherit" });

  const releaseBinDir = path.join(targetDir, ...(cross ? [target] : []), "release");
  const serverReleaseBinDir = path.join(serverTargetDir, ...(cross ? [target] : []), "release");
  const serviceBinary = path.join(serverReleaseBinDir, "emc2-mail-service.exe");
  const iconPath = path.join(repoRoot, "build", "icon.ico");
  const installerScript = path.join(repoRoot, "desktop", "gpui-prototype", "installer.nsi");
  mkdirSync(outDir, { recursive: true });
  const installerName = gpuiInstallerName(version);
  const zipName = gpuiUpdateZipName(version);
  const outFile = path.join(outDir, installerName);
  const makensis = findMakensis();

  const stageDir = mkdtempSync(path.join(tmpdir(), "emc2-gpui-stage-"));
  try {
    stageGpuiBundle(stageDir, {
      tray: path.join(releaseBinDir, "emc2-preview-tray.exe"),
      frontend: path.join(releaseBinDir, "emc2-gpui-prototype.exe"),
      service: serviceBinary,
      icon: iconPath,
    });
    writeWindowsUpdateZip(outDir, { version, stageDir, zipName });
    execFileSync(makensis, nsisInstallerArgs({ version, stageDir, outFile, iconPath, installerScript }),
      { cwd: repoRoot, stdio: "inherit" });
  } finally {
    rmSync(stageDir, { recursive: true, force: true, maxRetries: 3 });
  }

  if (!existsSync(outFile) || statSync(outFile).size === 0) {
    throw new Error(`GPUI installer was not produced: ${outFile}`);
  }
  writeWindowsManifest(outDir, { version, installerName, installerPath: outFile });
  console.log(`PASS: packaged ${installerName}, ${zipName} and latest.yml`);
  return outFile;
}

if (process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url) {
  try {
    packageGpuiWindows();
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}

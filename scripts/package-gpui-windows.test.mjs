import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { inflateRawSync } from "node:zlib";
import { findMakensis, gpuiInstallerName, gpuiUpdateZipName, nsisInstallerArgs, stageGpuiBundle, writeWindowsManifest, writeWindowsUpdateZip } from "./package-gpui-windows.mjs";

function readZipEntries(buffer) {
  const eocdOffset = buffer.lastIndexOf(Buffer.from([0x50, 0x4b, 0x05, 0x06]));
  assert.ok(eocdOffset >= 0, "ZIP archive is missing EOCD record");
  const entryCount = buffer.readUInt16LE(eocdOffset + 10);
  const centralDirOffset = buffer.readUInt32LE(eocdOffset + 16);
  const entries = new Map();
  let offset = centralDirOffset;
  for (let i = 0; i < entryCount; i += 1) {
    assert.equal(buffer.readUInt32LE(offset), 0x02014b50, "Invalid central directory header");
    const method = buffer.readUInt16LE(offset + 10);
    const compressedSize = buffer.readUInt32LE(offset + 20);
    const uncompressedSize = buffer.readUInt32LE(offset + 24);
    const nameLen = buffer.readUInt16LE(offset + 28);
    const extraLen = buffer.readUInt16LE(offset + 30);
    const commentLen = buffer.readUInt16LE(offset + 32);
    const localOffset = buffer.readUInt32LE(offset + 42);
    const name = buffer.subarray(offset + 46, offset + 46 + nameLen).toString("utf8");
    offset += 46 + nameLen + extraLen + commentLen;

    assert.equal(buffer.readUInt32LE(localOffset), 0x04034b50, "Invalid local file header");
    const localNameLen = buffer.readUInt16LE(localOffset + 26);
    const localExtraLen = buffer.readUInt16LE(localOffset + 28);
    const dataStart = localOffset + 30 + localNameLen + localExtraLen;
    const compressed = buffer.subarray(dataStart, dataStart + compressedSize);
    const raw = method === 0 ? compressed : method === 8 ? inflateRawSync(compressed) : null;
    assert.ok(raw !== null, `Unsupported ZIP compression method ${method}`);
    assert.equal(raw.length, uncompressedSize);
    entries.set(name, raw);
  }
  return entries;
}

test("gpuiInstallerName matches the canonical Windows x64 release installer name", () => {
  const name = gpuiInstallerName("0.4.1");
  assert.equal(name, "Emc2-0.4.1-win-x64.exe");
  assert.throws(() => gpuiInstallerName(""), /non-empty version/);
});

test("gpuiUpdateZipName matches the canonical Windows x64 direct update archive name", () => {
  const name = gpuiUpdateZipName("0.4.1");
  assert.equal(name, "Emc2-0.4.1-win-x64.zip");
  assert.throws(() => gpuiUpdateZipName(""), /non-empty version/);
});

test("writeWindowsUpdateZip creates a valid ZIP with all four staged GPUI files", () => {
  const root = mkdtempSync(path.join(tmpdir(), "emc2-gpui-zip-test-"));
  try {
    const inputs = {
      tray: path.join(root, "emc2-preview-tray.exe"),
      frontend: path.join(root, "emc2-gpui-prototype.exe"),
      service: path.join(root, "emc2-mail-service.exe"),
      icon: path.join(root, "icon.ico"),
    };
    for (const [label, file] of Object.entries(inputs)) writeFileSync(file, `synthetic-${label}-payload`);
    const stageDir = path.join(root, "stage");
    stageGpuiBundle(stageDir, inputs);
    const outDir = path.join(root, "out");
    const { zipPath, size } = writeWindowsUpdateZip(outDir, { version: "0.4.1", stageDir });
    assert.equal(path.basename(zipPath), "Emc2-0.4.1-win-x64.zip");
    assert.ok(size > 0);
    const archive = readFileSync(zipPath);
    assert.equal(archive.readUInt32LE(0), 0x04034b50);
    const entries = readZipEntries(archive);
    assert.deepEqual([...entries.keys()].sort(), [
      "Emc2.exe",
      "emc2-gpui-prototype.exe",
      "emc2-mail-service.exe",
      "icon.ico",
    ]);
    assert.equal(entries.get("Emc2.exe").toString("utf8"), "synthetic-tray-payload");
    assert.equal(entries.get("emc2-gpui-prototype.exe").toString("utf8"), "synthetic-frontend-payload");
    assert.equal(entries.get("emc2-mail-service.exe").toString("utf8"), "synthetic-service-payload");
    assert.equal(entries.get("icon.ico").toString("utf8"), "synthetic-icon-payload");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("findMakensis prefers explicit env, system NSIS, electron-builder cache, then PATH", () => {
  const explicit = findMakensis({
    env: { MAKENSIS: "D:\\Tools\\makensis.exe" },
    exists: (p) => p === "D:\\Tools\\makensis.exe",
    probe: () => false,
  });
  assert.equal(explicit, "D:\\Tools\\makensis.exe");

  const cached = findMakensis({
    env: { LOCALAPPDATA: "C:\\Users\\Test\\AppData\\Local" },
    exists: (p) =>
      p === "C:\\Users\\Test\\AppData\\Local\\electron-builder\\Cache\\nsis" ||
      p === "C:\\Users\\Test\\AppData\\Local\\electron-builder\\Cache\\nsis\\nsis-3.0.4.2\\Bin\\makensis.exe",
    readdir: () => ["nsis-3.0.4.1", "nsis-3.0.4.2"],
    probe: () => false,
  });
  assert.equal(
    cached,
    "C:\\Users\\Test\\AppData\\Local\\electron-builder\\Cache\\nsis\\nsis-3.0.4.2\\Bin\\makensis.exe",
  );

  const onPath = findMakensis({ env: {}, exists: () => false, probe: () => true });
  assert.equal(onPath, "makensis");

  assert.throws(
    () => findMakensis({ env: {}, exists: () => false, probe: () => false }),
    /Could not find makensis\.exe/,
  );
});

test("stageGpuiBundle stages the Emc2 tray launcher, GPUI window, Rust mail service, and icon", () => {
  const root = mkdtempSync(path.join(tmpdir(), "emc2-gpui-stage-test-"));
  try {
    const inputs = {
      tray: path.join(root, "emc2-preview-tray.exe"),
      frontend: path.join(root, "emc2-gpui-prototype.exe"),
      service: path.join(root, "emc2-mail-service.exe"),
      icon: path.join(root, "icon.ico"),
    };
    for (const [label, file] of Object.entries(inputs)) writeFileSync(file, `synthetic-${label}`);
    const stageDir = path.join(root, "stage");
    stageGpuiBundle(stageDir, inputs);
    assert.deepEqual(readdirSync(stageDir).sort(), [
      "Emc2.exe",
      "emc2-gpui-prototype.exe",
      "emc2-mail-service.exe",
      "icon.ico",
    ]);
    assert.equal(readFileSync(path.join(stageDir, "Emc2.exe"), "utf8"), "synthetic-tray");
    assert.equal(readFileSync(path.join(stageDir, "emc2-mail-service.exe"), "utf8"), "synthetic-service");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("writeWindowsManifest produces latest.yml accepted by the updater verifier", async () => {
  const root = mkdtempSync(path.join(tmpdir(), "emc2-gpui-manifest-test-"));
  try {
    const version = "0.4.1";
    const installerName = gpuiInstallerName(version);
    const installerPath = path.join(root, installerName);
    const payload = Buffer.from("synthetic-gpui-nsis-installer-bytes");
    writeFileSync(installerPath, payload);
    const { manifestPath, size } = writeWindowsManifest(root, {
      version,
      installerName,
      installerPath,
      releaseDate: "2026-12-08T00:00:00.000Z",
    });
    const raw = readFileSync(manifestPath, "utf8");
    const expectedSha512 = createHash("sha512").update(payload).digest("base64");
    assert.match(raw, new RegExp(`^version: ${version}$`, "m"));
    assert.match(raw, new RegExp(`^path: ${installerName}$`, "m"));
    assert.match(raw, new RegExp(`^\\s*size: ${size}$`, "m"));
    assert.ok(raw.includes(`sha512: ${expectedSha512}`));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("NSIS script installs Emc2 per-user with GPUI and Rust mail service binaries", () => {
  const nsi = readFileSync(new URL("../desktop/gpui-prototype/installer.nsi", import.meta.url), "utf8");
  assert.match(nsi, /RequestExecutionLevel user/);
  assert.match(nsi, /InstallDir "\$LOCALAPPDATA\\Programs\\Emc2-GPUI"/);
  assert.match(nsi, /File "\$\{STAGE_DIR\}\\Emc2\.exe"/);
  assert.match(nsi, /File "\$\{STAGE_DIR\}\\emc2-gpui-prototype\.exe"/);
  assert.match(nsi, /File "\$\{STAGE_DIR\}\\emc2-mail-service\.exe"/);
  assert.match(nsi, /File "\$\{STAGE_DIR\}\\icon\.ico"/);
  assert.match(nsi, /--force-run/);
});

test("NSIS receives UTF-8 and expands branded shortcut names", (t) => {
  const args = nsisInstallerArgs({
    version: "0.4.1", stageDir: "stage", outFile: "setup.exe", iconPath: "build/icon.ico",
    installerScript: fileURLToPath(new URL("../desktop/gpui-prototype/installer.nsi", import.meta.url)),
  });
  assert.deepEqual(args.slice(1, 3), ["/INPUTCHARSET", "UTF8"]);
  if (process.platform !== "win32") return;
  let makensis;
  try {
    makensis = findMakensis();
  } catch {
    t.diagnostic("NSIS unavailable; checked compiler arguments only.");
    return;
  }
  const nsi = execFileSync(makensis, ["/OUTPUTCHARSET", "UTF8", "/PPO", ...args], { encoding: "utf8" });
  assert.ok(nsi.includes('CreateShortcut "$SMPROGRAMS\\Emc².lnk" "$INSTDIR\\Emc2.exe" "" "$INSTDIR\\icon.ico"'));
  assert.ok(nsi.includes('CreateShortcut "$SMPROGRAMS\\Emc²\\Uninstall Emc².lnk"'));
  assert.ok(nsi.includes(' --set-shortcut-app-id "$SMPROGRAMS\\Emc².lnk"'));
  assert.ok(nsi.includes(' --set-shortcut-app-id "$DESKTOP\\Emc².lnk"'));
  assert.doesNotMatch(nsi, /CreateShortcut[^\r\n]*EmcÂ²/);
});

test("NSIS waits for Electron to quit before invoking the legacy uninstaller", () => {
  const nsi = readFileSync(new URL("../desktop/gpui-prototype/installer.nsi", import.meta.url), "utf8");
  assert.match(nsi, /\$\$dir = \$\$env:EMC2_LEGACY_INSTALL_DIR; if \(\$\$dir\) \{ \$\$dir = \[IO\.Path\]::GetFullPath\(\$\$dir\)\.TrimEnd\(\[char\]92\) \+ \[char\]92 \}/);
  assert.match(nsi, /if \(\$\$dir\) \{ if \(\$\$p\.ExecutablePath -and \$\$p\.ExecutablePath\.StartsWith\(\$\$dir, \[StringComparison\]::OrdinalIgnoreCase\)\) \{ exit 2 \}; continue \}/);
  assert.match(nsi, /Function WaitForElectronExit[\s\S]*?Get-CimInstance Win32_Process[\s\S]*?IfSilent ready\s+MessageBox MB_RETRYCANCEL[^\r\n]*\/SD IDCANCEL IDRETRY check\s+Return/);
  assert.match(nsi, /StrCpy \$4 "\$0"\s+Call WaitForElectronExit\s+StrCmp \$2 0 \+3\s+SetErrorLevel 1\s+Abort\s+ClearErrors\s+ExecWait[^\r\n]*--updated/);
});

test("NSIS guards both automatic launch paths if all-users Electron may hold the profile", () => {
  const nsi = readFileSync(new URL("../desktop/gpui-prototype/installer.nsi", import.meta.url), "utf8");
  assert.match(nsi, /!define MUI_FINISHPAGE_RUN_FUNCTION LaunchGpui/);
  assert.match(nsi, /Function \.onInstSuccess[\s\S]*?--force-run[^\r\n]*\s+IfErrors done\s+Call LaunchGpui\s+done:\s+FunctionEnd/);
  assert.match(nsi, /Function LaunchGpui\s+\$\{If\} \$MachineElectron == 1\s+StrCpy \$4 ""\s+Call WaitForElectronExit\s+\$\{If\} \$2 != 0\s+DetailPrint[^\r\n]*\s+Return\s+\$\{EndIf\}\s+\$\{EndIf\}\s+Exec "\$INSTDIR\\Emc2\.exe"/);
  assert.match(nsi, /\$\$sid = \[Security\.Principal\.WindowsIdentity\]::GetCurrent\(\)\.User\.Value/);
  assert.match(nsi, /Invoke-CimMethod -InputObject \$\$p -MethodName GetOwnerSid -ErrorAction SilentlyContinue[\s\S]*?if \(\$\$owner\.ReturnValue -eq 0 -and \$\$owner\.Sid -eq \$\$sid\) \{ exit 2 \}/);
  assert.doesNotMatch(nsi, /SessionId/);
});

test("NSIS warns about but does not uninstall all-users Electron from either registry view", () => {
  const nsi = readFileSync(new URL("../desktop/gpui-prototype/installer.nsi", import.meta.url), "utf8");
  assert.match(nsi, /SetRegView 64\s+!insertmacro FindMachineElectron\s+SetRegView 32\s+!insertmacro FindMachineElectron/);
  assert.match(nsi, /DetailPrint[^\r\n]*Keeping the all-users[^\r\n]*\s+MessageBox MB_OK\|MB_ICONINFORMATION[^\r\n]*will stay installed[^\r\n]*Windows Settings[^\r\n]*\/SD IDOK/);
  assert.match(nsi, /Call WarnAboutMachineElectron\s+ReadRegStr \$0 HKCU/);
  assert.match(nsi, /ExecWait[^\r\n]*\/currentuser \/S --updated/);
  assert.doesNotMatch(nsi, /ExecWait[^\r\n]*\/allusers/);
});

test("NSIS aborts on install file errors before removing Electron", () => {
  const nsi = readFileSync(new URL("../desktop/gpui-prototype/installer.nsi", import.meta.url), "utf8");
  const install = nsi.split('Section "Install"')[1].split("SectionEnd")[0];
  const writes = install.match(/^\s*(?:SetOutPath|File|WriteUninstaller)\b[^\r\n]*/gm).slice(0, 6);
  assert.equal(writes.length, 6);
  for (const write of writes) assert.ok(install.includes(`${write}\n  IfErrors installFilesFailed`) || install.includes(`${write}\r\n  IfErrors installFilesFailed`));
  assert.match(install, /installFilesFailed:\s+MessageBox[^\r\n]*The previous app has not been removed[^\r\n]*\s+SetErrorLevel 1\s+Abort\s+installFilesReady:\s+Call RemoveElectron/);
});

test("NSIS checks for overlapping legacy paths before writing the GPUI destination", () => {
  const nsi = readFileSync(new URL("../desktop/gpui-prototype/installer.nsi", import.meta.url), "utf8");
  assert.match(nsi, /Section "Install"\s+Call CheckDestination\s+ClearErrors\s+SetOutPath "\$INSTDIR"/);
  assert.match(nsi, /Function CheckDestination[\s\S]*?!insertmacro CheckDestinationAgainstElectron HKCU\s+SetRegView 64\s+!insertmacro CheckDestinationAgainstElectron HKLM\s+SetRegView 32\s+!insertmacro CheckDestinationAgainstElectron HKLM/);
  assert.match(nsi, /ExecWait[^\r\n]*--check-install-path[^\r\n]*\s+IfErrors unsafe\s+StrCmp \$1 0 \+1 unsafe/);
});

test("NSIS registers the uninstaller before attempting nonfatal Start and Desktop shortcuts", () => {
  const nsi = readFileSync(new URL("../desktop/gpui-prototype/installer.nsi", import.meta.url), "utf8");
  const install = nsi.split('Section "Install"')[1].split("SectionEnd")[0];
  const [registration, shortcuts] = install.split("!insertmacro RemoveShortcuts");
  assert.match(registration, /WriteRegStr HKCU "\$\{UNINSTALL_KEY\}" "UninstallString"/);
  assert.match(shortcuts, /CreateShortcut "\$SMPROGRAMS[^\r\n]*" "\$INSTDIR\\Emc2\.exe"[^\r\n]*\s+IfErrors startShortcutFailed\s+ExecWait[^\r\n]*--set-shortcut-app-id[^\r\n]*\s+IfErrors startShortcutFailed\s+StrCmp \$0 0 desktopShortcut\s+startShortcutFailed:\s+DetailPrint[^\r\n]*\s+MessageBox[^\r\n]*is installed/);
  assert.match(shortcuts, /CreateShortcut "\$DESKTOP[^\r\n]*\s+IfErrors desktopShortcutFailed\s+ExecWait[^\r\n]*--set-shortcut-app-id[^\r\n]*\s+IfErrors desktopShortcutFailed\s+StrCmp \$0 0 shortcutsReady\s+desktopShortcutFailed:\s+DetailPrint[^\r\n]*\s+shortcutsReady:\s+ClearErrors\s+!insertmacro RefreshShortcuts/);
  assert.doesNotMatch(shortcuts, /\bAbort\b|\bSetErrorLevel\b/);
});

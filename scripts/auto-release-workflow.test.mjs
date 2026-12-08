import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import vm from "node:vm";
import { releaseNotes } from "./release-notes.mjs";
import { releaseVersion } from "./release-version.mjs";

const workflow = readFileSync(new URL("../.github/workflows/release.yml", import.meta.url), "utf8").replace(/\r\n/g, "\n");
const job = (name) => workflow.slice(workflow.indexOf(`\n  ${name}:\n`) + 1).split(/\n  (?=[a-z0-9-]+:\n)/)[0];

test("only the budgeted CI and unified release workflows remain", () => {
  assert.deepEqual(readdirSync(new URL("../.github/workflows/", import.meta.url)).sort(), ["ci.yml", "release.yml"]);
  const ci = readFileSync(new URL("../.github/workflows/ci.yml", import.meta.url), "utf8").replace(/\r\n/g, "\n");
  assert.deepEqual(ci.match(/runs-on: \S+/g), ["runs-on: ubuntu-latest", "runs-on: ubuntu-latest", "runs-on: ubuntu-latest", "runs-on: windows-latest"]);
  const windows = ci.split("\n  windows:\n")[1];
  assert.match(windows, /needs: budget\n    if: needs\.budget\.outputs\.ok == 'true'\n    runs-on: windows-latest\n    timeout-minutes: 15\n/);
  assert.match(windows, /run: npx tsx --test --test-concurrency=1 --test-timeout=120000 desktop\/mac-source-update\.test\.ts scripts\/auto-release-workflow\.test\.mjs scripts\/web-deploy\.test\.mjs scripts\/web-startup\.test\.mjs server\/browser-access\.test\.ts\n/);
  assert.match(ci, /types: \[opened, synchronize, reopened, ready_for_review\]/);
  assert.match(ci, /paths-ignore:\n      - '\*\*\/\*\.md'\n      - 'docs\/\*\*'/);
  assert.match(ci, /if: github\.event_name == 'workflow_dispatch' \|\| !github\.event\.pull_request\.draft/);
  assert.doesNotMatch(ci, /labels\.\*\.name/);
  assert.match(ci, /if \[ "\$visibility" = public \]; then/);
  assert.match(ci, /--jq \.visibility \|\| echo unknown/);
  assert.match(ci, /select\(\.conclusion != "skipped"\)/);
  assert.match(ci, /if \[ "\$visibility" = private \]; then\n\s+gh api -X PUT "repos\/\$REPO\/actions\/workflows\/ci\.yml\/disable" \|\|/);
  assert.match(ci, /MAX_RUNS: 150/);
  assert.match(ci, /actions\/workflows\/ci\.yml\/disable/);
  assert.match(ci, /cancel-in-progress: true/);
  assert.doesNotMatch(ci, /\n  (push|schedule|merge_group|workflow_call):/);
  assert.equal(existsSync(new URL("../.github/dependabot.yml", import.meta.url)), false);
  const triggers = workflow.split("\non:\n")[1].split("\npermissions:")[0];
  assert.match(triggers, /^  push:\n    branches: \[main\]\n    paths-ignore:\n/);
  assert.match(triggers, /\n  workflow_dispatch:\n/);
  assert.doesNotMatch(workflow, /workflow_call|pull_request|merge_group/);
  assert.doesNotMatch(workflow, /npm version|git tag|git commit|git push/);
  assert.match(job("checks"), /!contains\(github\.event\.head_commit\.message, '\[skip release\]'\)/);
  assert.match(job("checks"), /run: echo "version=\$\(node scripts\/release-version\.mjs\)" >> "\$GITHUB_OUTPUT"/);
});

test("manual release requires an existing stable tag at the immutable build commit", { skip: process.platform === "win32" }, () => {
  const checks = job("checks");
  assert.match(checks, /ref: \$\{\{ github\.sha \}\}/);
  assert.match(checks, /fetch-depth: 0/);
  assert.ok(checks.indexOf("name: Require an existing stable version tag") < checks.indexOf("name: Run actionlint"));
  const command = checks.match(/- name: Require an existing stable version tag\n        if: github.event_name == 'workflow_dispatch' && !inputs\.nightly\n        shell: bash\n        run: \|\n([\s\S]*?)(?=      - )/)[1].replace(/^ {10}/gm, "");
  const dir = mkdtempSync(path.join(tmpdir(), "emc2-release-tag-"));
  try {
    const env = { ...process.env, GIT_AUTHOR_NAME: "Example", GIT_AUTHOR_EMAIL: "example@example.test", GIT_COMMITTER_NAME: "Example", GIT_COMMITTER_EMAIL: "example@example.test" };
    const git = (...args) => execFileSync("git", args, { cwd: dir, env, encoding: "utf8", stdio: "pipe" }).trim();
    git("init", "--quiet");
    git("commit", "--quiet", "--allow-empty", "-m", "Synthetic release source");
    const sha = git("rev-parse", "HEAD");
    for (const tag of ["v0.1.11", "v01.1.11", "v0.1.11-beta.1"]) git("tag", tag);
    const run = (ref, commit = sha) => execFileSync("bash", ["-e", "-o", "pipefail", "-c", command], { cwd: dir, env: { ...env, GITHUB_REF: ref, GITHUB_SHA: commit }, stdio: "pipe" });
    run("refs/tags/v0.1.11");
    git("tag", "-a", "v0.1.12", "-m", "Synthetic annotated tag");
    run("refs/tags/v0.1.12");
    for (const ref of ["refs/heads/main", "refs/tags/v01.1.11", "refs/tags/v0.1.11-beta.1", "refs/tags/v0.1.99"]) {
      assert.throws(() => run(ref), undefined, ref);
    }
    git("commit", "--quiet", "--allow-empty", "-m", "Another synthetic source");
    assert.throws(() => run("refs/tags/v0.1.11", git("rev-parse", "HEAD")));
    assert.equal(git("rev-parse", "refs/tags/v0.1.11^{commit}"), sha);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("the Windows installer retains its existing architecture and runner", () => {
  const platforms = [
    ["windows", "windows-x64", "windows-2025", "--win nsis --x64", 45],
  ];
  for (const [key, platform, runner, args, timeout] of platforms) {
    const body = job(key);
    assert.match(body, /needs: checks\n/);
    assert.ok(body.includes(`name: Test and package (${platform})`), key);
    assert.ok(body.includes(`PLATFORM: ${platform}\n`), key);
    assert.ok(body.includes(`runs-on: ${runner}\n`), key);
    assert.ok(body.includes(`BUILDER_ARGS: ${args}\n`), key);
    assert.ok(body.includes(`timeout-minutes: ${timeout}\n`), key);
    assert.match(body, /CSC_IDENTITY_AUTO_DISCOVERY: "false"/);
    assert.match(body, /\n    if: github.event_name != 'schedule' && !inputs.nightly \|\| needs.checks.outputs.nightly_version != ''/);
  }
  const steps = job("windows");
  assert.match(steps, /ref: \$\{\{ github\.sha \}\}/);
  assert.match(steps, /EMC2_BUILD_REF: \$\{\{ \(github\.event_name == 'push' \|\| env\.RELEASE_CHANNEL == 'nightly'\) && github\.sha \|\| github\.ref \}\}/);
  assert.match(steps, /EMC2_RELEASE_VERSION: \$\{\{ needs\.checks\.outputs\.version \}\}/);
  assert.match(steps, /run: node scripts\/set-build-version\.mjs/);
  assert.match(steps, /- run: npm ci --no-audit --no-fund\n      - run: npm run check:icons\n      - run: npm run build/);
  assert.match(steps, /name: Check desktop startup\n        if: runner.os != 'Linux'/);
  assert.match(steps, /--user-data-dir="\$\{\{ runner.temp \}\}\/emc2-check"/);
});

test("macOS release jobs ship only the native GPUI DMGs", () => {
  const arm = job("macos-arm64");
  const intel = job("macos-x64");
  for (const [body, arch, runner] of [[arm, "arm64", "macos-15"], [intel, "x64", "macos-15-intel"]]) {
    assert.ok(body.includes(`name: Test and package (macos-${arch})\n`));
    assert.ok(body.includes(`PLATFORM: macos-${arch}\n`));
    assert.ok(body.includes(`runs-on: ${runner}\n`));
    assert.ok(body.includes(`ARTIFACT: release/*-mac-${arch}-gpui.dmg\n`));
    assert.match(body, /needs: checks\n/);
    assert.match(body, /if: github.event_name != 'schedule' && !inputs.nightly \|\| needs.checks.outputs.nightly_version != ''/);
    assert.match(body, /timeout-minutes: 45\n/);
    assert.match(body, /shell: bash --noprofile --norc -eo pipefail \{0\}/);
    assert.doesNotMatch(body, /electron|npm ci|BUILDER_ARGS|NODE_ARCH/);
  }
  assert.match(arm, /steps: &macos-gpui-steps/);
  assert.match(intel, /steps: \*macos-gpui-steps/);
  assert.match(arm, /ref: \$\{\{ github\.sha \}\}/);
  assert.match(arm, /hashFiles\('server-rs\/Cargo\.lock', 'desktop\/gpui-prototype\/Cargo\.lock'\)/);
  const install = 'rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal --target "$RUST_TARGET"';
  const packageCommand = 'bash scripts/package-gpui-macos.sh "$RUST_TARGET"';
  assert.ok(arm.includes(install));
  assert.ok(arm.indexOf(install) < arm.indexOf(packageCommand));
  assert.ok(arm.includes(packageCommand));
  assert.ok(arm.indexOf("node scripts/set-build-version.mjs") < arm.indexOf(packageCommand));
  assert.ok(arm.indexOf(packageCommand) < arm.indexOf("name: Upload installer"));
  assert.match(arm, /if-no-files-found: error/);
});

test("desktop packaging provisions the crate's Rust version and each installer target before building", () => {
  const manifest = readFileSync(new URL("../server-rs/Cargo.toml", import.meta.url), "utf8");
  const [, minimum] = manifest.match(/^rust-version = "([\d.]+)"$/m);
  const steps = job("windows");
  assert.ok(workflow.includes(`RUSTUP_TOOLCHAIN: "${minimum}.0"`));
  const install = 'rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal --target "$RUST_TARGET"';
  assert.ok(steps.includes(install));
  assert.ok(steps.indexOf(install) < steps.indexOf("run: npm run build"));
  assert.match(steps, /key: cargo-registry-\$\{\{ runner\.os \}\}-\$\{\{ env\.RUST_TARGET \}\}-\$\{\{ env\.RUSTUP_TOOLCHAIN \}\}-\$\{\{ hashFiles\('server-rs\/Cargo\.lock'\) \}\}/);
  for (const [name, target] of [
    ["linux", "x86_64-unknown-linux-gnu"],
    ["windows", "x86_64-pc-windows-msvc"],
    ["macos-arm64", "aarch64-apple-darwin"],
    ["macos-x64", "x86_64-apple-darwin"],
  ]) assert.ok(job(name).includes(`RUST_TARGET: ${target}\n`), name);
});

test("Linux tests and uploads only the native x64 AppImage with its Rust service", () => {
  const linux = job("linux");
  assert.match(linux, /runs-on: ubuntu-22\.04/);
  assert.match(linux, /- run: npm ci --no-audit --no-fund\n        env:\n          ELECTRON_SKIP_BINARY_DOWNLOAD: "1"\n      - run: npm test/);
  assert.match(linux, /actions\/checkout@[^\n]+\n        with:\n          persist-credentials: false\n          ref: \$\{\{ github\.sha \}\}/);
  assert.match(linux, /EMC2_RELEASE_VERSION: \$\{\{ needs\.checks\.outputs\.version \}\}/);
  assert.match(linux, /run: node scripts\/set-build-version\.mjs/);
  assert.match(linux, /Install Rust toolchain[\s\S]*cargo test --release --locked --target "\$RUST_TARGET" --manifest-path desktop\/gpui-prototype\/Cargo.toml[\s\S]*cargo build --release --locked --target "\$RUST_TARGET" --manifest-path server-rs\/Cargo.toml/);
  assert.match(linux, /appimagetool-x86_64\.AppImage[\s\S]*sha256sum --check --strict[\s\S]*bash scripts\/package-gpui-linux\.sh/);
  assert.match(linux, /--check-startup --user-data-dir "\$RUNNER_TEMP\/emc2-gpui-check"[\s\S]*name: installer-linux-x64\n          path: release\/\*\.AppImage/);
  assert.doesNotMatch(linux, /electron-builder|latest-linux\.yml|check-release-assets\.ts/);
});

test("failed workflow or tag checks fail the required Linux job before checkout", () => {
  const linux = job("linux");
  assert.match(linux, /needs: checks\n    if: always\(\) && needs\.checks\.result != 'skipped'/);
  const guard = linux.match(/- name: Require successful checks\n        if: ([^\n]+)\n        run: ([^\n]+)/);
  assert.ok(guard, "shared steps must reject an unsuccessful Checks job");
  assert.ok(linux.indexOf(guard[0]) < linux.indexOf("uses: actions/checkout@"));
  assert.equal(guard[2], "exit 1");
  for (const result of ["success", "failure", "cancelled", "skipped"]) {
    assert.equal(vm.runInNewContext(guard[1], { needs: { checks: { result } } }), result !== "success");
  }
});

test("release checks retain pinned actions, Node and checksum-verified actionlint", () => {
  const pins = {
    "actions/checkout": "3d3c42e5aac5ba805825da76410c181273ba90b1",
    "actions/setup-node": "949feb2413d6458794dcd2491c4babbbce0c15c1",
    "actions/cache": "55cc8345863c7cc4c66a329aec7e433d2d1c52a9",
    "actions/upload-artifact": "cf430e030ddbb5b0abf93d22962f4752f3646cd9",
    "actions/download-artifact": "9000827ccba6bdab643e8b6fd33ac0654aef8333",
  };
  const actions = [...workflow.matchAll(/uses: ([\w/-]+)@(\S+)/g)];
  assert.deepEqual([...new Set(actions.map(([, name]) => name))].sort(), Object.keys(pins).sort());
  for (const [, name, sha] of actions) assert.equal(sha, pins[name], name);
  assert.match(workflow, /node-version-file: \.nvmrc/);
  assert.equal(readFileSync(new URL("../.nvmrc", import.meta.url), "utf8").trim(), "24.22.1");
  const checks = job("checks");
  assert.match(checks, /releases\/download\/v1\.7\.12\/actionlint_1\.7\.12_linux_amd64\.tar\.gz/);
  assert.match(checks, /8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8[^\n]+sha256sum --check --strict/);
});

test("installer steps preserve unpublished builds and updater integrity before upload", () => {
  const steps = job("windows");
  assert.equal((steps.match(/electron-builder \$\{\{ env.BUILDER_ARGS \}\} --publish never/g) ?? []).length, 1);
  assert.match(steps, /name: Create installer\n        if: runner.os != 'macOS'/);
  assert.match(steps, /name: Verify updater metadata and installer integrity\n        if: runner.os != 'macOS'/);
  assert.ok(steps.indexOf("scripts/check-release-assets.ts") < steps.indexOf("name: Upload installer"));
  assert.match(steps, /if-no-files-found: error\n          retention-days: 1\n          compression-level: 0\n          overwrite: true/);
  assert.match(job("windows"), /release\/\*\.exe\n        release\/latest.yml/);
  const pkg = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));
  assert.match(pkg.scripts.test, /^tsx --test --test-concurrency=1 --test-timeout=120000 /);
  assert.equal(pkg.build.afterPack, "scripts/sign-mac.cjs");
  assert.equal(pkg.build.mac.identity, null);
  assert.equal(pkg.build.mac.notarize, false);
  assert.equal(pkg.build.dmg.sign, false);
  assert.doesNotMatch(workflow, /TEST_SHARD|check-runs|id: plan/);
  assert.match(steps, /key: electron-\$\{\{ runner\.os \}\}-\$\{\{ env\.NODE_ARCH \|\| runner\.arch \}\}/);
});

test("publication needs all four successful builds and validates artifacts before publishing", () => {
  const publish = job("publish");
  const builds = workflow.slice(0, workflow.indexOf("\n  publish:"));
  assert.match(builds, /permissions:\n  contents: read/);
  assert.doesNotMatch(builds, /contents: write/);
  assert.match(publish, /needs: \[checks, linux, windows, macos-arm64, macos-x64\]/);
  assert.match(publish, /if: github.event_name == 'push' \|\| startsWith\(github.ref, 'refs\/tags\/v'\) \|\| needs.checks.outputs.nightly_version != ''/);
  assert.doesNotMatch(publish, /always\(|continue-on-error/);
  assert.match(publish, /permissions:\n      contents: write/);
  assert.ok(publish.indexOf("actions/checkout@") < publish.indexOf("actions/download-artifact@"));
  assert.match(publish, /digest-mismatch: error/);
  assert.ok(publish.indexOf("node scripts/prepare-release-assets.mjs") < publish.indexOf("gh release create"));
  assert.match(publish, /prepare-release-assets.mjs release "\$\{RELEASE_VERSION:-\$\{GITHUB_REF_NAME#v\}\}"/);
  assert.ok(publish.indexOf("name: Create the release tag") < publish.indexOf("gh release create"));
  assert.match(publish, /test "\$sha" = "\$GITHUB_SHA"/);
  assert.match(publish, /gh release create "\$\{TAG\}"/);
  assert.match(publish, /\.\/\*\.exe \.\/\*\.dmg \.\/\*\.AppImage latest.yml SHA256SUMS.txt/);
  assert.match(publish, /--verify-tag/);
  assert.doesNotMatch(publish, /sha256sum/);
  assert.match(workflow, /group: .*'nightly' \|\| 'release'/);
  assert.match(workflow, /cancel-in-progress: false/);
});

test("publishing validates existing lightweight and annotated tags by their commit", { skip: process.platform === "win32" }, () => {
  const command = job("publish").match(/- name: Create the release tag\n[\s\S]*?        run: \|\n([\s\S]*?)(?=      - )/)[1].replace(/^ {10}/gm, "");
  const dir = mkdtempSync(path.join(tmpdir(), "emc2-publish-tag-"));
  try {
    const env = { ...process.env, GIT_AUTHOR_NAME: "Example", GIT_AUTHOR_EMAIL: "example@example.test", GIT_COMMITTER_NAME: "Example", GIT_COMMITTER_EMAIL: "example@example.test", GITHUB_REPOSITORY: "example/emc2" };
    const git = (...args) => execFileSync("git", args, { cwd: dir, env, encoding: "utf8", stdio: "pipe" }).trim();
    git("init", "--quiet");
    git("commit", "--quiet", "--allow-empty", "-m", "Synthetic release source");
    const sha = git("rev-parse", "HEAD");
    git("tag", "v0.3.1");
    git("tag", "-a", "v0.4.0", "-m", "Synthetic annotated release");
    git("tag", "-a", "v0.4.2", "-m", "Synthetic nested annotated release", "v0.4.0");
    assert.notEqual(git("rev-parse", "v0.4.0"), sha);
    git("commit", "--quiet", "--allow-empty", "-m", "Synthetic later source");

    const mock = `
      gh() {
        test "$1" = api || return 1
        case "$2" in
          repos/example/emc2/git/ref/tags/*)
            local oid
            oid=$(git rev-parse --verify "refs/tags/\${2##*/}") || return 1
            if [[ "$4" == .object.sha ]]; then
              printf '%s\\n' "$oid"
            else
              printf '%s\\t%s\\n' "$(git cat-file -t "$oid")" "$oid"
            fi
            ;;
          repos/example/emc2/git/tags/*)
            local target
            target=$(git cat-file tag "\${2##*/}" | sed -n '1s/^object //p') || return 1
            printf '%s\\t%s\\n' "$(git cat-file -t "$target")" "$target"
            ;;
          repos/example/emc2/git/refs)
            [[ "$4" == "ref=refs/tags/$TAG" && "$6" == "sha=$GITHUB_SHA" ]] || return 1
            ! git show-ref --verify --quiet "refs/tags/$TAG"
            ;;
          *) return 1 ;;
        esac
      }
    `;
    const run = (TAG, GITHUB_SHA = sha) => execFileSync("bash", ["-e", "-o", "pipefail", "-c", mock + command], { cwd: dir, env: { ...env, TAG, GITHUB_SHA }, stdio: "pipe" });
    run("v0.3.1");
    run("v0.4.0");
    run("v0.4.2");
    assert.throws(() => run("v0.4.0", git("rev-parse", "HEAD")));
    run("v0.4.1");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("release notes come from CHANGELOG.md before tagging or publishing", () => {
  const publish = job("publish");
  assert.equal(existsSync(new URL("../.github/release.yml", import.meta.url)), false);
  assert.doesNotMatch(workflow, /--generate-notes/);
  const local = readFileSync(new URL("./release.mjs", import.meta.url), "utf8").replace(/\r\n/g, "\n");
  assert.doesNotMatch(local, /--generate-notes/);
  assert.match(local, /releaseNotes\(.*, \{ allowUnreleased: true, fragmentDirectory: path\.join\(root, "changes"\) \}\)/);
  assert.match(local, /"--notes-file",\n\s+notesPath,/);
  assert.match(publish, /if \[ "\$GITHUB_EVENT_NAME" = push \]; then args\+=\(--allow-unreleased\); fi/);
  assert.match(publish, /node scripts\/release-notes\.mjs "\$\{RELEASE_VERSION:-\$\{GITHUB_REF_NAME#v\}\}" "\$\{args\[@\]\}" > "\$RUNNER_TEMP\/release-notes\.md"/);
  assert.match(publish, /--notes-file "\$RUNNER_TEMP\/release-notes\.md"/);
  const notes = publish.indexOf("name: Write release notes from CHANGELOG.md");
  assert.ok(publish.indexOf("actions/checkout@") < notes);
  assert.ok(notes < publish.indexOf("name: Create the release tag"));
  assert.ok(notes < publish.indexOf("gh release create"));
});

test("an eligible minor-version push uses its exact release notes without Unreleased entries", () => {
  const changelog = "## Unreleased\n\n## 0.4.0 - 2026-12-07\n\n### Changed\n\n- Electron uses Rust by default.\n";
  const selected = releaseVersion("0.4.0", ["v0.3.0"]);
  assert.equal(selected, "0.4.0");
  assert.equal(releaseNotes(changelog, selected, { allowUnreleased: true }), "### Changed\n\n- Electron uses Rust by default.\n");
});

test("a prepared minor release publishes the collected fragments and legacy notes", () => {
  const cwd = mkdtempSync(path.join(tmpdir(), "emc2-minor-notes-"));
  try {
    const script = fileURLToPath(new URL("./release-notes.mjs", import.meta.url));
    const notes = (...args) => execFileSync(process.execPath, [script, ...args], { cwd, encoding: "utf8" });
    const version = releaseVersion("0.4.0", ["v0.3.0"]);
    assert.equal(version, "0.4.0");
    writeFileSync(path.join(cwd, "CHANGELOG.md"), "## Unreleased\n\n### Fixed\n\n- Legacy fix.\n");
    mkdirSync(path.join(cwd, "changes"));
    writeFileSync(path.join(cwd, "changes", "mail-service.changed.md"), "Electron uses Rust by default.\n");
    notes("--collect", version);
    assert.deepEqual(readdirSync(path.join(cwd, "changes")), []);
    assert.equal(notes(version, "--allow-unreleased"), "### Changed\n\n- Electron uses Rust by default.\n\n### Fixed\n\n- Legacy fix.\n");
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

test("nightlies share release packaging and publish versioned prereleases only when due", () => {
  const publish = job("publish");
  const recheck = publish.indexOf("run: node scripts/nightly-release.mjs --verify");
  assert.ok(recheck > 0 && recheck < publish.indexOf("name: Create the release tag"));
  assert.match(publish, /fetch-depth: 0/);
  assert.match(workflow, /\n  schedule:\n    - cron: "8,38 \* \* \* \*"\n  workflow_dispatch:\n/);
  assert.match(job("checks"), /vars\.PAUSE_NIGHTLY != 'true'[\s\S]*run: node scripts\/nightly-release\.mjs/);
  assert.match(job("linux"), /needs\.checks\.outputs\.nightly_version != ''/);
  assert.match(job("linux"), /EMC2_NIGHTLY_VERSION: \$\{\{ needs\.checks\.outputs\.nightly_version \}\}/);
  assert.match(job("publish"), /TAG: v\$\{\{ needs\.checks\.outputs\.nightly_version \|\| needs\.checks\.outputs\.version \}\}/);
  assert.match(job("publish"), /if \[ "\$RELEASE_CHANNEL" = nightly \]; then\n\s+args=\(--prerelease --latest=false/);
  assert.doesNotMatch(workflow, /gh release delete|refs\/heads\/nightly/);
});

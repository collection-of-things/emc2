# Intersects validation

Use the `intersects` MCP tools, or the `intersects` CLI when the MCP tools are not loaded, when a
change needs a real Windows, macOS or Linux machine that the current host cannot provide. Do not ask
a person to run a check that Intersects can run.

## Choose a computer

1. Read the available computers first with the `computers` MCP tool or `intersects computers --json`.
2. Use a ready paired computer or GitHub route for the target OS. Ask the person before using
   instabox, Daytona, Namespace, Azure or another cloud computer that can cost money.
3. Pairing, provider sign-in, full access, tester keys and download keys are person actions. If one
   is missing, report the step the person must take.
4. Read `intersects.json` before starting work. Treat `layout_issues`, `proc.orphan`, `mcp.*` and
   `spawn.*` findings as bugs to fix, not noise.

## One-shot checks

After changing anything that spawns processes, builds paths, reads environment variables, touches
install steps, npm scripts or file names:

1. Run `scan`.
2. Run `check_start` for the real target machine when a route is ready.
3. Fix every finding marked as an error and run the check again until it passes or report the missing
   route.

Long tools return a `jobId`; read the result with `job_status` (`mode: "wait"` waits).

This repository is public, so GitHub-hosted Windows runs do not use the account's included Actions
minutes, but they still use runner time and have hard limits. Start `check_start` or a session only
when Windows evidence is needed, batch fixes before running again, stop sessions as soon as they are
done, and check `budget` when unsure. A GitHub Windows session lives at most 8 minutes and closes
after 3 idle minutes. Fresh Rust builds can be longer than that on a cold runner, so prefer a paired
or persistent machine for iterative desktop work when one is ready. Plan the steps first, work
without pauses, and call `session_stop` as soon as a reply has `session_warning`. If a run is refused
for the budget, tell the person instead of retrying.

## Interactive desktop checks

For UI work on the GPUI desktop app:

1. `session_start` for the target OS, passing its `sessionId` to every session tool.
2. `launch` the configured `gpui-dev` app.
3. Use `ui_snapshot` to read the element tree; a new snapshot expires old refs.
4. Drive it with `ui_act`, `window`, `wait_for` and `ui_screenshot`.
5. After code changes, use `sync`, then `exec` to rebuild.
6. Always finish with `session_stop`; it writes the replay page for the person.

## CLI fallback

From the project folder, use `intersects computers --json` and `intersects session list --json`
before starting a computer. Start with `intersects session start --session ID --machine NAME --json`
or the approved cloud route. Use `intersects session status --session ID --json`,
`intersects session call METHOD '{"field":"value"}' --session ID --json`,
`intersects session sync --session ID --json`, then `intersects session stop --session ID --json`.
Calls use driver methods such as `launch`, `tree`, `click`, `type`, `window` and `screenshot`. MCP
snapshot refs belong to their server and cannot be reused here. CLI commands wait for their result,
so there is no MCP job to poll. Never retry uncertain input.

`intersects projects list --json`, `intersects reports --json` and `intersects setup status --json`
show saved projects, reports and prerequisites. Pause and resume are person controls. An agent waits
for the person to resume; it never runs `session resume` or changes full access to get past a hold.
Sending a report requires the person's preview and consent in the app each time.

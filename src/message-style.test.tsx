import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { JSDOM } from "jsdom";
import { renderToStaticMarkup } from "react-dom/server";
import { MessageText } from "./mail/MessageContent";
import { FormattedMail } from "./mail/FormattedMail";
import { AppearanceSettings } from "./settings/AppearanceSettings";
import { defaultAppearance } from "./appearance";
import type { Mail } from "../shared/types";
import { MailList } from "./mail/MailList";
import { BulkSelectionContext, selectionKey } from "./mail/bulk-selection";
import { InboxTabs } from "./mail/InboxTabs";
import { inboxTabs } from "../shared/inbox-tabs";

// The stylesheet entry imports one file per area; jsdom does not follow @import.
const stylesheet = () => readFileSync(new URL("./style.css", import.meta.url), "utf8")
  .match(/@import "[^"]+";/g)!
  .map((line) => readFileSync(new URL(line.slice(9, -2), import.meta.url), "utf8")).join("\n");

test("opaque sticky date captions cover the rows scrolling beneath them", () => {
  const dom = new JSDOM('<div class="mail-window-date"><div class="group">Today</div></div>');
  try {
    dom.window.document.head.insertAdjacentHTML("beforeend", `<style>${stylesheet()}</style>`);
    const style = dom.window.getComputedStyle(dom.window.document.querySelector(".group")!);
    assert.equal(style.position, "sticky");
    assert.equal(style.backgroundColor, "var(--rebuild-canvas)");
  } finally { dom.window.close(); }
});

test("the interface bundles Inter before platform fallbacks", () => {
  const entry = readFileSync(new URL("./main.tsx", import.meta.url), "utf8");
  assert.match(entry, /@fontsource-variable\/inter/);
  assert.match(entry, /@fontsource-variable\/inter\/wght-italic\.css/);
  assert.match(stylesheet(), /--font-ui:\s*"Inter Variable",\s*Inter,/);
  const packageJson = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8")) as { dependencies: Record<string, string> };
  assert.equal(packageJson.dependencies["@fontsource-variable/inter"], "5.3.0");
});

test("the list width re-evaluates the text scale where the preference lives", () => {
  // --text-scale is written inline on .app, so --list-width must be declared
  // there; the :root expression would always resolve with the fallback.
  const rules = stylesheet();
  assert.match(rules, /\.app\s*\{[^}]*--list-width:\s*clamp\(320px,\s*calc\(31vw \* var\(--text-scale/);
});

test("rendered mail rows keep their gutter across checkbox states after the complete stylesheet cascade", () => {
  const mail: Mail = { id: "a:1", accountId: "a", remoteId: "1", sender: "Team", address: "sender@example.com",
    to: "reader@example.com", subject: "Work", preview: "Preview", body: "", date: 1, unread: true,
    category: "important", relevance: 2, reason: "", archived: false, snoozedUntil: null };
  const dom = new JSDOM("<!doctype html>");
  try {
    dom.window.document.head.insertAdjacentHTML("beforeend", `<style>${stylesheet()}</style>`);
    for (const density of ["compact", "comfortable"] as const) for (const narrow of [false, true]) {
      for (const state of ["absent", "unchecked", "checked"] as const) {
        const selected = new Set(state === "checked" ? [selectionKey(mail)] : []);
        dom.window.document.body.innerHTML = renderToStaticMarkup(<div className={`list ${density}`}>
          <BulkSelectionContext.Provider value={state === "absent" ? null : { selected, disabled: false, toggle: () => {} }}>
            <MailList messages={[mail]} selectedId={undefined} density={density} narrow={narrow} sort="newest"
              opening="double" accounts={[]} listRef={{ current: null }} focusSelection={false}
              onOpen={() => {}} onSelect={() => {}} onMenu={() => {}} onMenuKey={() => {}} />
          </BulkSelectionContext.Provider>
        </div>);
        const context = `${density}, narrow=${narrow}, checkbox=${state}`;
        const row = dom.window.document.querySelector(".mail-window-row > .mail-row > .row")!;
        const checkbox = dom.window.document.querySelector(".mail-select");
        assert.ok(row, context);
        assert.equal(checkbox?.getAttribute("aria-checked"), state === "absent" ? undefined : String(state === "checked"), context);
        // Rows without selection use the plain inset. When selection is
        // available, content moves behind a persistent left rail whose
        // checkbox aligns with Select all.
        assert.equal(dom.window.getComputedStyle(row).paddingLeft, state === "absent" ? "var(--row-gutter, 16px)" : "calc(var(--row-gutter, 16px) + var(--row-select-room))", context);
        assert.equal(dom.window.getComputedStyle(dom.window.document.querySelector(".list")!)
          .getPropertyValue("--row-gutter"), "var(--row-inset)", context);
        if (checkbox) {
          const style = dom.window.getComputedStyle(checkbox);
          assert.equal(style.position, "absolute", context);
          assert.equal(style.left, "calc(var(--row-inset, var(--select-gutter)) + 7px * var(--text-scale, 1))", context);
          assert.equal(style.right, "auto", context);
          assert.equal(style.top, "50%", context);
          assert.equal(style.transform, "translateY(-50%)", context);
        }
      }
    }
    // Touch keeps a visible checkbox column ahead of the avatar.
    assert.match(stylesheet(), /@media not \(\(hover: hover\) and \(pointer: fine\)\) \{\s*\.list \{ --row-gutter: calc\(var\(--row-inset\) \+ 16px/);
    assert.match(stylesheet(), /@media \(width >= 760px\) and \(hover: hover\) and \(pointer: fine\) \{\s*\.list \.mail-select \{ opacity: 0;/,
      "pointer rows hide resting checkboxes");
    assert.match(stylesheet(), /\.list:has\(\.mail-select\[aria-checked="true"\]\) \.mail-select \{ opacity: 1;/,
      "active bulk selection reveals every row checkbox");
    assert.match(stylesheet(), /\.list \.row::before\s*\{[^}]*inset:\s*1px 8px[^}]*border-radius:\s*8px/s,
      "row state paints as an inset rounded pill");
    assert.match(stylesheet(), /\.list \.row-actions\s*\{[^}]*z-index:\s*2/s,
      "hover actions stay above row content inside the inset pill");
    assert.match(stylesheet(), /@media \(forced-colors: active\) \{\s*\.list \.row:focus-visible \{ outline:\s*2px solid Highlight/s,
      "forced colors keeps a real keyboard focus outline");
  } finally { dom.window.close(); }
});

test("unread dots badge the avatar corner in every layout and the account dot stays inline on the meta line", () => {
  const accounts = [
    { id: "a", email: "one@example.test", provider: "imap" as const },
    { id: "b", email: "two@example.test", provider: "gmail" as const },
  ];
  const mail: Mail = { id: "a:1", accountId: "a", remoteId: "1", sender: "Team", address: "sender@example.com",
    to: "reader@example.com", subject: "Work", preview: "Preview", body: "", date: 1, unread: true,
    category: "important", relevance: 2, reason: "", archived: false, snoozedUntil: null };
  const dom = new JSDOM("<!doctype html>");
  try {
    dom.window.document.head.insertAdjacentHTML("beforeend", `<style>${stylesheet()}</style>`);
    const rules = stylesheet();
    // The badge hangs off the avatar's lower-right corner, ringed by the row
    // surface through --unread-ring in every hover, bulk and selected state.
    assert.match(rules, /\.avatar \.unread-dot \{[^}]*right:\s*-2px[^}]*bottom:\s*-2px[^}]*box-shadow:\s*0 0 0 2px var\(--unread-ring/s);
    assert.match(rules, /\.mail-row:hover \.row:not\(\.selected\) \{ --unread-ring: var\(--row-hover-bed\)/);
    assert.match(rules, /\.list \.row\.selected \{ --unread-ring: var\(--hover\)/);
    assert.match(rules, /\.list \.mail-row\.bulk-selected > \.row \{ --unread-ring: var\(--accent-soft\)/);
    assert.match(rules, /\.workspace\[data-reader-open\] \.list \.row\.selected \{ --unread-ring: var\(--selected-card\)/);
    // Headers keep sharing the one selection gutter with the row checkboxes.
    assert.match(rules, /\.mail-view-head[^}]*padding-inline-start:\s*var\(--select-gutter\)/);
    assert.match(rules, /\.mail-category-bar[^}]*var\(--select-gutter\)/);
    // A narrow list column reuses the compact avatar so sender text keeps room.
    assert.match(rules, /@container \(max-width: 400px\) \{\s*\.list \.mail-row:has\(> \.row\.card\) \{[^}]*--avatar-size:\s*24px/s);
    for (const [density, narrow, isCard] of [["compact", false, false], ["compact", true, true], ["comfortable", false, false]] as const) {
      const context = `${density}, narrow=${narrow}`;
      dom.window.document.body.innerHTML = renderToStaticMarkup(<div className={`list ${density}`}>
        <MailList messages={[mail]} selectedId={undefined} density={density} narrow={narrow} sort="newest"
          opening="double" accounts={accounts} listRef={{ current: null }} focusSelection={false}
          onOpen={() => {}} onSelect={() => {}} onMenu={() => {}} onMenuKey={() => {}} />
      </div>);
      const row = dom.window.document.querySelector(".mail-window-row > .mail-row > .row")!;
      assert.ok(row, context);
      const dots = [...row.querySelectorAll(".unread-dot")];
      assert.equal(dots.length, 1, context);
      assert.ok(dots[0].parentElement?.classList.contains("avatar"), `${context}: every layout badges the avatar`);
      // No earlier layer may hide the avatar that carries the unread badge.
      assert.notEqual(dom.window.getComputedStyle(row.querySelector(".avatar")!).display, "none", `${context}: avatar visible`);
      assert.doesNotMatch(rules, /\.avatar > :not\(\.unread-dot\)\s*\{[^}]*opacity:\s*0(?:[;}])/, `${context}: hover and selection never hide the sender avatar`);
      assert.doesNotMatch(rules, /\.row\.card::after\s*\{\s*left:\s*18px/, `${context}: no layer pins the hairline into the avatar slot`);
      // Every message is the only child of its window wrapper, so a
      // :last-child rule would hide every hairline.
      assert.equal(row.closest(".mail-window-row")?.children.length, 1, context);
      assert.doesNotMatch(rules, /\.mail-row:last-child \.row::after/, `${context}: hairlines are not hidden on every row`);
      assert.equal(dots[0].getAttribute("aria-hidden"), "true", context);
      const accountDot = row.querySelector(".row-account .account-dot");
      assert.ok(accountDot, context);
      assert.equal(accountDot!.nextElementSibling?.textContent, "one@example.test", context);
      if (isCard) assert.equal(dom.window.getComputedStyle(accountDot!).verticalAlign, "middle", context);
    }
  } finally { dom.window.close(); }
});

test("Inbox categories keep every readable name on one row while the bar has room", () => {
  const dom = new JSDOM("<!doctype html>");
  try {
    dom.window.document.head.insertAdjacentHTML("beforeend", `<style>${stylesheet()}</style>`);
    for (const reading of ["full", "split"]) for (const active of inboxTabs) {
      dom.window.document.body.innerHTML = renderToStaticMarkup(<div className="app"><div className="app-main"><div className="mail-view">
        <div className="mail-category-bar"><div className="rail-select" /><InboxTabs tab={active.id} unread={new Map(inboxTabs.map(({ id }) => [id, 3]))} onTab={() => {}} /></div>
        <div className={`workspace${reading === "split" ? " split" : ""}`} />
      </div></div></div>);
      if (reading === "split") {
        const strip = dom.window.getComputedStyle(dom.window.document.querySelector(".inbox-tabs")!);
        assert.equal(strip.display, "flex", "the strip stays a flex row, never a grid");
        assert.equal(strip.flexWrap, "nowrap", "categories keep one row beside the reader");
        const bar = dom.window.getComputedStyle(dom.window.document.querySelector(".mail-category-bar")!);
        assert.equal(bar.height, "44px", "the base rail keeps its single-row height before the desktop Zen compaction");
        assert.equal(bar.alignItems, "center", "the select-all stays centred on the row");
        assert.ok(["", "0", "0px"].includes(dom.window.getComputedStyle(dom.window.document.querySelector(".rail-select")!).marginTop), "the two-row midline offset is gone");
      }
      for (const button of dom.window.document.querySelectorAll<HTMLButtonElement>(".inbox-tabs button")) {
        const label = button.querySelector(".tab-label")!;
        const style = dom.window.getComputedStyle(label);
        const selected = button.getAttribute("aria-current") === "page";
        assert.equal(button.title, label.textContent);
        assert.equal(style.position, "static", `${reading}: ${button.title} keeps its name on the row`);
        assert.ok(button.querySelector("svg"));
        assert.notEqual(dom.window.getComputedStyle(button.querySelector(".tab-count")!).display, "none");
      }
    }
  } finally { dom.window.close(); }
});

test("the split category strip never wraps or caps to the list column, and falls back to icon and count", () => {
  const css = stylesheet();
  assert.doesNotMatch(css, /\.inbox-tabs[^{]*\{[^}]*repeat\(3/, "the three-column grid is gone");
  assert.doesNotMatch(css, /max-width:\s*calc\(var\(--list-width\)/, "the list-column cap is gone");
  assert.doesNotMatch(css, /\.mail-view:has\(\.workspace\.split\)\s+\.mail-category-bar\s+\.rail-select/, "no select-all midline offset remains");
  assert.match(css, /\.mail-view\s+\.inbox-tabs\s*\{[^}]*flex-wrap:\s*nowrap/, "the strip stays on one row");
  assert.match(css, /\.mail-category-bar\s*\{[^}]*container-type:\s*inline-size[^}]*container-name:\s*category-bar/, "the bar is a named size container");
  assert.match(css, /@container\s+category-bar\s*\(max-width:\s*60em\)\s*\{\s*\.mail-view\s+\.inbox-tabs\s+button:not\(\.active\)\s+\.tab-label\s*\{[^}]*clip-path:\s*inset\(50%\)/,
    "only inactive names hide when one row cannot fit");
  assert.match(css, /\.mail-category-bar\s*\{\s*height:\s*40px/s, "the desktop category rail compacts to 40px");
});

test("dark selection is distinct and rebuild headers and footers retain shared geometry", () => {
  const dom = new JSDOM('<div class="app"><main class="workspace split"><div class="list"><div class="mail-row"><button class="row card selected"></button></div></div></main><section class="work-pane"><header class="main-head"></header></section><div class="compose-dialog"><footer class="compose-footer"></footer></div></div>');
  try {
    const document = dom.window.document;
    document.documentElement.dataset.scheme = "dark";
    document.head.insertAdjacentHTML("beforeend", `<style>${stylesheet()}</style>`);
    const style = (selector: string) => dom.window.getComputedStyle(document.querySelector(selector)!);
    assert.equal(style(".row").backgroundColor, "var(--selected)", "the list cursor uses a neutral fill");
    document.querySelector(".mail-row")!.classList.add("bulk-selected");
    assert.equal(style(".row").backgroundColor, "var(--accent-soft)", "bulk selection is distinct from the list cursor");
    document.querySelector(".workspace")!.setAttribute("data-reader-open", "");
    document.querySelector(".mail-row")!.classList.remove("bulk-selected");
    assert.equal(style(".row").backgroundColor, "var(--selected-card)", "the opened row uses the reader selection fill");
    assert.equal(style(".main-head").height, "auto");
    assert.equal(style(".compose-footer").minHeight, "var(--app-footer-height)");
  } finally { dom.window.close(); }
});

test("theme choices grow above accent swatches without inheriting the mail-row height", () => {
  const dom = new JSDOM("<!doctype html>");
  const previousWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
  Object.defineProperty(globalThis, "window", { configurable: true, value: dom.window });
  try {
    const document = dom.window.document;
    document.body.innerHTML = renderToStaticMarkup(<>
      <AppearanceSettings value={defaultAppearance} scheme="dark" onChange={() => true} />
      <div className="row" />
    </>);
    document.head.insertAdjacentHTML("beforeend", `<style>${stylesheet()}</style>`);
    const height = (selector: string) => dom.window.getComputedStyle(document.querySelector(selector)!).height;
    assert.ok(["", "auto"].includes(height(".settings-row.stacked")), "Theme rows must grow with their previews and labels");
    assert.equal(height(".theme-preview"), "56px");
    assert.equal(height(".accent-choices button"), "22px");
    assert.equal(height(".row"), "calc(var(--mail-row-medium) * var(--text-scale, 1))", "Mail rows keep shared scaled windowing geometry");
  } finally {
    if (previousWindow) Object.defineProperty(globalThis, "window", previousWindow);
    else Reflect.deleteProperty(globalThis, "window");
    dom.window.close();
  }
});

test("image status styles preserve body paragraph size, spacing and sender presentation", () => {
  const markup = renderToStaticMarkup(<section className="message-images">
    <div className="message-body"><MessageText text="Plain text" />
      <FormattedMail html='<p>Formatted text</p><p style="font-size:24px">Large text</p>'
        showImages={false} privacy={false} renderText={(text) => text} redactText={(text) => text} />
    </div><p role="status">Loading images</p>
  </section>);
  const dom = new JSDOM(`<style></style>${markup}`);
  try {
    const document = dom.window.document;
    document.querySelector("style")!.textContent = stylesheet();
    // jsdom does not resolve inherited font sizes, so read the first specified ancestor.
    const fontSize = (element: Element): string => {
      for (let current: Element | null = element; current; current = current.parentElement) {
        const size = dom.window.getComputedStyle(current).fontSize;
        if (size) return size;
      }
      return "";
    };
    const paragraphs = [...document.querySelectorAll(".message-body p")];
    assert.deepEqual(paragraphs.map(fontSize), [15, 15, 24].map(size => `calc(${size}px * var(--text-scale, 1))`));
    assert.deepEqual(paragraphs.map((p) => dom.window.getComputedStyle(p).marginBottom), ["18px", "18px", "18px"]);
    assert.equal(fontSize(document.querySelector('[role="status"]')!), "calc(13px * var(--text-scale, 1))");
  } finally { dom.window.close(); }
});

test("sender colors, backgrounds, borders and links use the app theme", () => {
  const markup = renderToStaticMarkup(<div className="message-body">
    <FormattedMail html='<table bgcolor="#fff" style="border:2px solid #000"><tbody><tr><td style="color:black;background:#fff;border:1px dashed red">Text <a href="https://example.com" style="color:black"><strong style="color:black">Link</strong></a><a href="javascript:alert(1)">Unsafe</a></td></tr></tbody></table>'
      showImages={false} privacy={false} renderText={(text) => text} redactText={(text) => text} />
  </div>);
  const dom = new JSDOM(markup);
  try {
    const document = dom.window.document;
    const css = stylesheet();
    document.head.insertAdjacentHTML("beforeend", `<style>${css}</style>`);
    const table = document.querySelector("table")!;
    const cell = document.querySelector("td")!;
    const link = document.querySelector("a")!;
    assert.match(table.getAttribute("style") || "", /border:\s*2px solid var\(--line\)/);
    // jsdom drops declarations after a border shorthand containing a CSS variable.
    assert.match(table.getAttribute("style") || "", /background-color:\s*transparent/);
    assert.equal(cell.style.color, "");
    assert.match(cell.getAttribute("style") || "", /background-color:\s*transparent/);
    assert.match(cell.getAttribute("style") || "", /border:\s*1px dashed var\(--line\)/);
    assert.equal(link.style.color, "var(--link)");
    assert.equal((link.querySelector("strong") as HTMLElement).style.color, "");
    assert.equal((cell.querySelector("span") as HTMLElement).style.color, "");
    assert.equal((cell.querySelector("span") as HTMLElement).style.textDecoration, "");
    assert.match(css, /\.formatted-mail a\s*\{[^}]*text-decoration-thickness:\s*1px/);
  } finally { dom.window.close(); }
});


test("selected mail rail grows around wrapping counts and actions without a scroll-only toolbar", () => {
  const dom = new JSDOM('<div class="mail-category-bar"><div class="rail-select"></div><div class="rail-actions"><div class="rail-triage" data-selection="true"><span class="rail-count">200 messages selected; selection limited to 200</span><span class="rail-tools"><button class="tool">Move to Trash</button></span></div></div></div>');
  try {
    dom.window.document.head.insertAdjacentHTML("beforeend", `<style>${stylesheet()}</style>`);
    const style = (selector: string) => dom.window.getComputedStyle(dom.window.document.querySelector(selector)!);
    assert.equal(style(".mail-category-bar").height, "auto");
    assert.equal(style(".rail-select").alignSelf, "center");
    assert.equal(style(".rail-triage").flexWrap, "wrap");
    assert.equal(style(".rail-tools").flexWrap, "wrap");
    assert.notEqual(style(".rail-triage").overflowX, "auto");
    assert.notEqual(style(".rail-count").whiteSpace, "nowrap");
  } finally { dom.window.close(); }
});

test("Today keeps an empty reader closed and a selected reader on the working surface", () => {
  const css = stylesheet();
  assert.match(css, /\.today-layout:not\(\.has-selection\)\s*\{[^}]*grid-template-columns:\s*minmax\(0, 1fr\)/s);
  assert.match(css, /\.today-layout:not\(\.has-selection\) > \.today-reader\s*\{[^}]*display:\s*none/s);
  assert.match(css, /\.project-layout:not\(\.has-selection\)\s*\{[^}]*grid-template-columns:\s*minmax\(0, 1fr\) 290px/s);
  assert.match(css, /\.project-layout:not\(\.has-selection\) > \.today-reader\s*\{[^}]*display:\s*block/s);
  assert.match(css, /\.today-reader\s*\{\s*background:\s*var\(--surface\);?\s*\}/s);
  assert.doesNotMatch(css, /\.today-reader\s*\{[^}]*var\(--chrome\)/s);
});

test("provider marks keep brand colors and Inbox category icons stay monochrome", () => {
  const css = stylesheet();
  // No bare .provider-icon path fill: Gmail's SVG carries its own colors, so a
  // generic currentColor rule would flatten it back to grayscale.
  // The literal ".provider-icon svg path" (with a space) does not match the
  // iCloud-specific rule ".provider-icon.icloud svg path".
  assert.doesNotMatch(css, /\.provider-icon svg path/s);
  assert.match(css, /\.provider-icon\.icloud\s*\{[^}]*color:\s*#3d9bff/s);
  assert.match(css, /:root\[data-scheme="light"\] \.provider-icon\.icloud\s*\{[^}]*color:\s*#1877d6/s);
  assert.match(css, /\.provider-icon\.icloud svg path\s*\{[^}]*fill:\s*currentColor/s);
  // Bundled marks render as a full-tile image over a transparent tile, so
  // Fastmail, Yahoo and recognized IMAP domains keep their own brand colors.
  assert.match(css, /\.provider-icon\[data-brand\]\s*\{[^}]*background:\s*transparent/s);
  assert.match(css, /\.provider-icon img\s*\{[^}]*width:\s*100%[^}]*height:\s*100%/s);
  assert.doesNotMatch(css, /\.inbox-tabs button\[data-tab=[^\]]+\] > svg\s*\{[^}]*color:\s*var\(/s,
    "no category carries a fixed icon hue");
  assert.match(css, /\.mail-category-bar \.inbox-tabs button > svg\s*\{[^}]*color:\s*currentColor/s,
    "category icons stay monochrome");
  assert.match(css, /\.mail-category-bar \.inbox-tabs button\.active\s*\{[^}]*background:\s*var\(--accent-soft\)/s,
    "only the active category pill uses accent");
});

test("the brand shape is scoped to composer and sidebar selection while Send later stays secondary", () => {
  const css = stylesheet();
  const viewportCss = readFileSync(new URL("./styles/viewport.css", import.meta.url), "utf8");
  assert.doesNotMatch(viewportCss, /\.sidebar-primary > \.primary-button\.new-message:first-of-type[^{]*\{[^}]*(?:background|color|box-shadow):/s,
    "the Zen chrome pass does not restyle the primary New message treatment");
  assert.match(css, /\.sidebar-primary > \.primary-button\.new-message:first-of-type\s*\{[^}]*border-radius:\s*var\(--radius-mark-sm\)/s);
  assert.match(css, /\.sidebar-group \.sliding-wash\s*\{[^}]*border-radius:\s*var\(--radius-mark-sm\)/s);
  assert.match(css, /\.sidebar-group \.sliding-wash\s*\{[^}]*background:\s*var\(--accent-soft\)/s);
  assert.match(css, /\.app-search-toolbar \.search\s*\{[^}]*flex:\s*0 1 560px[^}]*max-width:\s*560px/s);
  assert.match(css, /\.app-toolbar :is\(\.icon, \.commands-button\)\s*\{[^}]*flex-shrink:\s*0[^}]*width:\s*32px[^}]*height:\s*32px/s);
  assert.match(css, /@container \(max-width: 900px\)\s*\{\s*\.app-search-toolbar \.search\s*\{\s*min-width:\s*120px/s);
  assert.match(css, /\.compose-dialog \.compose-actions > \.compose-send\s*\{[^}]*border-radius:\s*var\(--radius-mark-sm\)/s);
  assert.match(css, /\.compose-dialog \.compose-actions > \.compose-schedule\s*\{(?=[^}]*border:\s*1px solid var\(--line-2\))(?=[^}]*background:\s*transparent)/s);
  assert.match(css, /width:\s*min\(720px, calc\(100vw - 40px\)\);\s*height:\s*min\(700px, calc\(100dvh - 96px\)\);/s);
  assert.match(css, /\.compose-dialog \.compose-body-scope\s*\{[^}]*flex:\s*1 0 auto[^}]*min-height:\s*0/s);
  assert.doesNotMatch(css, /\.sliding-hover/);
});

test("the working viewport is one clipped rounded surface inset from the window frame", () => {
  const entry = readFileSync(new URL("./style.css", import.meta.url), "utf8");
  assert.match(entry, /frontend-rebuild\.css";\s*@import "\.\/styles\/viewport\.css";\s*@import "\.\/styles\/responsive\.css"/,
    "viewport rules load after the rebuild layout and before the phone overrides");
  const css = readFileSync(new URL("./styles/viewport.css", import.meta.url), "utf8");
  const desktop = css.slice(css.indexOf("@media (width >= 760px)"));
  assert.match(desktop, /\.app-viewport\s*\{[^}]*margin:\s*var\(--frame-gap\);[^}]*overflow:\s*hidden;[^}]*border-radius:\s*var\(--radius-window\)/s,
    "the viewport clips its panes inside a uniform gap that separates it from the header and sidebar");
  assert.match(desktop, /\.app\.frame-flush \.app-viewport\s*\{[^}]*margin-right:\s*0;[^}]*margin-bottom:\s*0;/s,
    "the flush choice drops only the right and bottom window-edge gaps");
  assert.match(desktop, /:root:not\(\[data-glass\]\) \.app \.sidebar\s*\{\s*background:\s*transparent/,
    "the sidebar joins the header and the mat as one continuous surface");
  assert.match(desktop, /\.sidebar\s*\{\s*border-right:\s*0;?\s*\}[^}]*\.app-toolbar\s*\{\s*border-bottom:\s*0/s,
    "the sidebar and toolbar share the frame without hairlines");
  assert.doesNotMatch(css, /backdrop-filter|mask|filter:/, "the frame adds no blur or mask");
  assert.ok(css.indexOf(".app-viewport {") < css.indexOf("@media (width >= 760px)"), "phone widths keep a flush column");
  assert.match(css, /--radius-window:\s*8px/);
});

import { useEffect, useRef, useState } from "preact/hooks";
import { Icon, type IconName } from "../lib/icons";
import { detectOs, type Installer } from "../lib/release";
import { GITHUB_REPO, RELEASES } from "../lib/site";
import { currentTheme, onThemeChange, setTheme } from "../lib/theme";

type Command = {
  id: string;
  group: "Download" | "Go to" | "Project" | "Page";
  label: string;
  alias?: string;
  detail?: string;
  icon: IconName;
  run: () => void;
};

/* Read visible sizes when Commands opens or the release changes, and follow the page's current link on activation. */
const installer = (key: Installer, label: string): Command => ({
  id: `download-${key}`,
  group: "Download",
  label,
  detail: document.querySelector(`[data-file]:not([hidden]) [data-asset-size="${key}"]`)?.textContent?.trim(),
  icon: "archive",
  run: () => {
    const link = document.querySelector<HTMLAnchorElement>(`a[data-installer="${key}"]`);
    window.location.assign(link?.href ?? RELEASES);
  },
});

const section = (hash: string, label: string, icon: IconName): Command => ({
  id: `go-${hash}`,
  group: "Go to",
  alias: hash,
  label,
  icon,
  run: () => window.location.assign(`#${hash}`),
});

const project = (id: string, url: string, label: string, icon: IconName): Command => ({
  id: `project-${id}`,
  group: "Project",
  label,
  icon,
  run: () => void window.open(url, "_blank", "noopener,noreferrer"),
});

const buildCommands = (): Command[] => {
  const dark = currentTheme() === "dark";
  return [
    installer("windows", "Download for Windows"),
    installer("mac-arm64", "Download for macOS, Apple silicon"),
    installer("mac-x64", "Download for macOS, Intel"),
    installer("linux", "Download for Linux"),
    section("features", "Built for the keyboard", "rows"),
    section("inside", "Everything in its place", "rows"),
    section("privacy", "Private by design", "eye"),
    section("compare", "Why switch", "tag"),
    section("download", "All downloads and checksums", "receipt"),
    section("faq", "Questions", "search"),
    project("github", GITHUB_REPO, "View on GitHub", "newspaper"),
    project("releases", RELEASES, "Releases", "archive"),
    project("changelog", `${GITHUB_REPO}/blob/main/CHANGELOG.md`, "Changelog", "newspaper"),
    project("security", `${GITHUB_REPO}/blob/main/SECURITY.md`, "Security policy", "eye"),
    project("issues", `${GITHUB_REPO}/issues`, "Report a bug", "compose"),
    {
      id: "theme",
      group: "Page",
      label: dark ? "Switch to light theme" : "Switch to dark theme",
      icon: "eye",
      run: () => setTheme(dark ? "light" : "dark"),
    },
  ];
};

/* every query word must appear, in any order */
const matches = (command: Command, query: string) => {
  const text = `${command.label} ${command.group} ${command.alias ?? ""}`.toLowerCase();
  return query.toLowerCase().split(/\s+/).every((word) => text.includes(word));
};

/**
 * The page's own Commands window, opened with ⌘K / Ctrl K like the app's, or
 * by any `[data-palette-open]` button. It is a native <dialog>, so the browser
 * traps focus, closes it on Escape and keeps it above the page frame.
 */
export default function CommandPalette() {
  const dialog = useRef<HTMLDialogElement>(null);
  const field = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  /* empty while closed, so the window is only in the page while in use */
  const [commands, setCommands] = useState<Command[]>([]);
  const [query, setQuery] = useState("");
  const [selection, setSelection] = useState(0);
  const shown = commands.filter((command) => matches(command, query));
  const cursor = Math.min(selection, Math.max(0, shown.length - 1));

  useEffect(() => {
    const show = () => {
      setCommands(buildCommands());
      setQuery("");
      setSelection(0);
      dialog.current?.showModal();
    };
    const mac = detectOs() === "mac";
    const onChord = (event: KeyboardEvent) => {
      if (event.isComposing || event.keyCode === 229) return;
      const chord = mac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
      if (!chord || event.altKey || event.shiftKey || event.key.toLowerCase() !== "k") return;
      event.preventDefault();
      if (event.repeat) return;
      if (dialog.current?.open) dialog.current.close();
      else show();
    };
    const refreshCommands = () => {
      if (dialog.current?.open) setCommands(buildCommands());
    };
    const openers = document.querySelectorAll<HTMLButtonElement>("[data-palette-open]");
    openers.forEach((opener) => {
      opener.addEventListener("click", show);
      opener.disabled = false;
    });
    const stopThemeListener = onThemeChange(refreshCommands);
    addEventListener("keydown", onChord);
    addEventListener("emc2:release", refreshCommands);
    return () => {
      openers.forEach((opener) => {
        opener.disabled = true;
        opener.removeEventListener("click", show);
      });
      stopThemeListener();
      removeEventListener("keydown", onChord);
      removeEventListener("emc2:release", refreshCommands);
    };
  }, []);

  /* the field renders after the dialog opens, so it takes focus then */
  useEffect(() => field.current?.focus(), [commands.length]);

  useEffect(() => {
    list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [cursor, query]);

  const run = (command: Command | undefined) => {
    if (!command) return;
    dialog.current?.close();
    command.run();
  };

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.isComposing || event.keyCode === 229) return;
    if (event.key === "Enter") {
      event.preventDefault();
      run(shown[cursor]);
      return;
    }
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    if (!shown.length) return;
    const step = event.key === "ArrowDown" ? 1 : -1;
    setSelection((cursor + step + shown.length) % shown.length);
  };

  return (
    <dialog
      aria-label="Commands"
      className="pal"
      onClick={(event) => {
        /* a click on the backdrop lands on the dialog itself */
        if (event.target === event.currentTarget) event.currentTarget.close();
      }}
      onKeyDown={(event) => {
        if (event.key === "Escape") event.stopPropagation();
      }}
      onClose={() => setCommands([])}
      ref={dialog}
    >
      {commands.length > 0 && (
        <div className="pal-win" data-ui onKeyDown={onKeyDown}>
          <label className="pal-field">
            <Icon name="search" size={16} />
            <span className="visually-hidden">Search commands</span>
            <input
              aria-activedescendant={shown[cursor] && `pal-${shown[cursor].id}`}
              aria-controls="pal-list"
              aria-expanded="true"
              autocomplete="off"
              onInput={(event) => {
                setQuery(event.currentTarget.value);
                setSelection(0);
              }}
              placeholder="Search downloads, sections and links"
              ref={field}
              role="combobox"
              spellcheck={false}
              type="text"
              value={query}
            />
          </label>
          <div className="pal-list" data-lenis-prevent id="pal-list" ref={list} role="listbox">
            {shown.length === 0 && <p className="pal-empty">Nothing matches “{query}”</p>}
            {shown.map((command, index) => (
              <div
                aria-selected={index === cursor}
                className={`pal-item${command.group !== shown[index - 1]?.group ? " first" : ""}`}
                id={`pal-${command.id}`}
                key={command.id}
                onClick={() => run(command)}
                onPointerMove={() => setSelection(index)}
                role="option"
              >
                <Icon name={command.icon} size={15} />
                <span className="pal-label">{command.label}</span>
                {command.detail && <span className="pal-detail">{command.detail}</span>}
              </div>
            ))}
          </div>
        </div>
      )}
    </dialog>
  );
}

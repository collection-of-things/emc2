import { useEffect, useRef, useState } from "preact/hooks";
import { detectOs } from "../lib/release";
import { targetsVisibleDemo } from "../lib/demo-focus";

type Cap = {
  /* KeyboardEvent.code values that press this cap */
  codes: string[];
  label: string;
  /* width in quarter-units; a plain key is 4 and every row adds up to 60 */
  w: number;
  /* wide keys carry a small legend at the bottom, like real modifiers */
  mod?: boolean;
};

const keys = (codes: string, labels: string): Cap[] => {
  const legends = labels.split(" ");
  return codes.split(" ").map((code, index) => ({ codes: [code], label: legends[index], w: 4 }));
};
const mod = (code: string, label: string, w: number): Cap => ({ codes: [code], label, w, mod: true });

/** The 60% board with the legends the visitor's own keyboard prints. */
const layout = (mac: boolean): Cap[][] => [
  [
    ...keys(
      "Backquote Digit1 Digit2 Digit3 Digit4 Digit5 Digit6 Digit7 Digit8 Digit9 Digit0 Minus Equal",
      "` 1 2 3 4 5 6 7 8 9 0 - ="
    ),
    mod("Backspace", mac ? "delete" : "backspace", 8),
  ],
  [
    mod("Tab", "tab", 6),
    ...keys("KeyQ KeyW KeyE KeyR KeyT KeyY KeyU KeyI KeyO KeyP BracketLeft BracketRight", "Q W E R T Y U I O P [ ]"),
    { codes: ["Backslash"], label: "\\", w: 6 },
  ],
  [
    mod("CapsLock", "caps", 7),
    ...keys("KeyA KeyS KeyD KeyF KeyG KeyH KeyJ KeyK KeyL Semicolon Quote", "A S D F G H J K L ; '"),
    mod("Enter", mac ? "return" : "enter", 9),
  ],
  [
    mod("ShiftLeft", "shift", 9),
    ...keys("KeyZ KeyX KeyC KeyV KeyB KeyN KeyM Comma Period Slash", "Z X C V B N M , . /"),
    mod("ShiftRight", "shift", 11),
  ],
  [
    mod("ControlLeft", mac ? "control" : "ctrl", 5),
    ...(mac
      ? [mod("AltLeft", "option", 5), mod("MetaLeft", "⌘", 5)]
      : [mod("MetaLeft", "win", 5), mod("AltLeft", "alt", 5)]),
    { codes: ["Space"], label: "", w: 25 },
    ...(mac
      ? [mod("MetaRight", "⌘", 5), mod("AltRight", "option", 5)]
      : [mod("AltRight", "alt", 5), mod("ControlRight", "ctrl", 5)]),
    { codes: ["ArrowLeft"], label: "←", w: 3 },
    { codes: ["ArrowUp", "ArrowDown"], label: "↑↓", w: 4 },
    { codes: ["ArrowRight"], label: "→", w: 3 },
  ],
];

export type BoardCommand = { key: string; code: string; short: string };

const typing = (target: EventTarget | null) =>
  target instanceof HTMLElement &&
  (target.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName));

/**
 * The on-page keyboard under the command demo. The command keys are lit and
 * pick their command on click; while the board is on screen the visitor's own
 * keys do the same. It is a picture of the shortcuts, so it is hidden from
 * assistive tech and touch layouts; the listbox above is the real control.
 */
export default function Keyboard({
  commands,
  active,
  onPick,
}: {
  commands: BoardCommand[];
  active: number;
  onPick: (index: number) => void;
}) {
  const [rows] = useState(() => layout(detectOs() === "mac"));
  const [down, setDown] = useState<ReadonlySet<string>>(new Set());
  const board = useRef<HTMLDivElement>(null);
  /* the latest picker, so the listeners below bind once */
  const pick = useRef(onPick);
  pick.current = onPick;

  useEffect(() => {
    const node = board.current;
    if (!node || typeof IntersectionObserver !== "function") return;
    let onScreen = false;
    const clear = () => setDown(new Set());
    const observer = new IntersectionObserver(
      ([entry]) => {
        onScreen = entry.intersectionRatio >= 0.6;
        if (!onScreen) clear();
      },
      { threshold: [0, 0.6, 1] }
    );
    observer.observe(node);

    const press = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      if (typing(event.target) || document.querySelector("dialog[open]")) return;
      if (!onScreen && !targetsVisibleDemo(event.target, ".feat-grid")) return;
      if (!node.getClientRects().length) return;
      if (targetsVisibleDemo(event.target, ".appwin-hero")) return;
      setDown((current) => new Set(current).add(event.code));
      if (event.metaKey || event.ctrlKey || event.altKey) return;
      const index = commands.findIndex((command) => command.key === event.key.toLowerCase());
      if (index < 0) return;
      /* "/" opens quick find in some browsers; the board has it here */
      event.preventDefault();
      if (!event.repeat) pick.current(index);
    };
    const release = (event: KeyboardEvent) => {
      /* a released ⌘ swallows the keyup of whatever it was held with */
      if (event.code.startsWith("Meta")) return clear();
      setDown((current) => {
        const next = new Set(current);
        next.delete(event.code);
        return next;
      });
    };
    /* capture gives this board first refusal when it overlaps the hero inbox */
    addEventListener("keydown", press, true);
    addEventListener("keyup", release);
    addEventListener("blur", clear);
    return () => {
      observer.disconnect();
      removeEventListener("keydown", press, true);
      removeEventListener("keyup", release);
      removeEventListener("blur", clear);
    };
  }, []);

  return (
    <div aria-hidden="true" className="kbd" ref={board}>
      {rows.map((caps, row) => (
        <div className="kbd-row" key={row}>
          {caps.map((cap) => {
            const index = commands.findIndex((command) => cap.codes.includes(command.code));
            const lit = index >= 0;
            const palette = cap.codes.includes("KeyK");
            const classes = ["kcap"];
            if (cap.mod) classes.push("mod");
            if (lit) classes.push("lit");
            if (lit && index === active) classes.push("on");
            if (palette) classes.push("hint");
            if (cap.codes.some((code) => down.has(code))) classes.push("down");
            return (
              <button
                className={classes.join(" ")}
                key={cap.codes[0]}
                onClick={lit ? () => onPick(index) : undefined}
                style={{ "--w": cap.w }}
                tabIndex={-1}
                type="button"
              >
                <span className="kcap-top">
                  <span>{cap.label}</span>
                  {lit && <span className="kcap-s">{commands[index].short}</span>}
                  {palette && <span className="kcap-s">Commands</span>}
                </span>
              </button>
            );
          })}
        </div>
      ))}
    </div>
  );
}

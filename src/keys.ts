/** Display labels for `KeyboardEvent.code` names. */

const MODIFIER_ORDER = [
  "ControlLeft",
  "ControlRight",
  "AltLeft",
  "AltRight",
  "ShiftLeft",
  "ShiftRight",
  "MetaLeft",
  "MetaRight",
];

export function isModifier(code: string): boolean {
  return MODIFIER_ORDER.includes(code);
}

/** Modifiers first, in a stable order, then other keys. */
export function sortKeys(codes: string[]): string[] {
  return [...codes].sort((a, b) => {
    const ia = MODIFIER_ORDER.indexOf(a);
    const ib = MODIFIER_ORDER.indexOf(b);
    return (ia < 0 ? 99 : ia) - (ib < 0 ? 99 : ib);
  });
}

/** The macOS modifier symbol for a key, if it has one. */
export function keyGlyph(code: string, mac: boolean): string | null {
  if (!mac) return null;
  if (code.startsWith("Control")) return "⌃";
  if (code.startsWith("Alt")) return "⌥";
  if (code.startsWith("Shift")) return "⇧";
  if (code.startsWith("Meta")) return "⌘";
  return null;
}

export function keyLabel(code: string, mac: boolean): string {
  const side = code.endsWith("Left") ? "Left " : code.endsWith("Right") ? "Right " : "";
  if (code.startsWith("Control")) return `${side}${mac ? "Control" : "Ctrl"}`;
  if (code.startsWith("Alt")) return `${side}${mac ? "Option" : "Alt"}`;
  if (code.startsWith("Shift")) return `${side}Shift`;
  if (code.startsWith("Meta")) return `${side}${mac ? "Command" : "Win"}`;
  if (code.startsWith("Key")) return code.slice(3);
  if (code.startsWith("Digit")) return code.slice(5);
  if (code.startsWith("Arrow")) return `${code.slice(5)} Arrow`;
  const named: Record<string, string> = {
    Space: "Space",
    Backquote: "`",
    Minus: "-",
    Equal: "=",
    BracketLeft: "[",
    BracketRight: "]",
    Backslash: "\\",
    Semicolon: ";",
    Quote: "'",
    Comma: ",",
    Period: ".",
    Slash: "/",
    Escape: "Esc",
    Enter: mac ? "Return" : "Enter",
  };
  return named[code] ?? code;
}

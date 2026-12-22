// Use the physical code in every keyboard layout. The global shortcut parser
// accepts "Super" for the Windows key, and older config files can contain aliases.
export const modifiers = ["Ctrl", "Alt", "Shift", "Super"];
const letters = Array.from("ABCDEFGHIJKLMNOPQRSTUVWXYZ");
const digits = Array.from("0123456789");
const fnKeys = Array.from({ length: 24 }, (_, i) => "F" + (i + 1));
const other = [
  "Space", "Enter", "Home", "End", "Insert", "Delete", "Backspace", "PageUp", "PageDown",
  "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Tab", "Escape", "Pause", "ScrollLock",
  "CapsLock", "PrintScreen", "Backquote", "Backslash", "BracketLeft", "BracketRight",
  "Comma", "Equal", "Minus", "Period", "Quote", "Semicolon", "Slash",
];
const numpad = [
  ...digits.map(d => "Numpad" + d), "NumpadAdd", "NumpadSubtract", "NumpadMultiply",
  "NumpadDivide", "NumpadEnter", "NumpadDecimal", "NumLock",
];
const media = [
  "AudioVolumeUp", "AudioVolumeDown", "AudioVolumeMute", "MediaPlay", "MediaPause",
  "MediaPlayPause", "MediaStop", "MediaTrackNext", "MediaTrackPrevious",
];

export const groups = [
  { keys: letters, en: "Letters", ru: "Буквы" },
  { keys: digits, en: "Numbers", ru: "Цифры" },
  { keys: fnKeys, en: "Function keys", ru: "Функциональные" },
  { keys: other, en: "Other keys", ru: "Другие клавиши" },
  { keys: numpad, en: "Number pad", ru: "Цифровой блок" },
  { keys: media, en: "Media keys", ru: "Мультимедиа" },
];
const all = groups.flatMap(group => group.keys);
const known = new Map([...modifiers, ...all].map(name => [name.toLowerCase(), name]));
const mac = typeof navigator !== "undefined" && /Mac/i.test(navigator.platform);
export const windows = typeof navigator !== "undefined" && /Win/i.test(navigator.platform);

export function keyName(key: string, ru: boolean) {
  const special: Record<string, string> = {
    Space: ru ? "Пробел" : "Space",
    Super: mac ? "Cmd" : windows ? "Win" : "Super",
    Escape: "Esc", PageUp: "Page Up", PageDown: "Page Down",
    ArrowUp: "↑", ArrowDown: "↓", ArrowLeft: "←", ArrowRight: "→",
    NumpadAdd: "Num +", NumpadSubtract: "Num −", NumpadMultiply: "Num ×",
    NumpadDivide: "Num /", NumpadDecimal: "Num .", NumpadEnter: "Num Enter",
    Backquote: "\u0060", Backslash: "\\", BracketLeft: "[", BracketRight: "]",
    Comma: ",", Equal: "=", Minus: "-", Period: ".", Quote: "'", Semicolon: ";", Slash: "/",
  };
  return special[key] ?? key.replace(/^Numpad(\d)$/, "Num $1");
}

export function physicalKey(code: string) {
  return code.replace(/^Key([A-Z])$/i, "$1").replace(/^Digit(\d)$/i, "$1");
}

export function parseShortcut(shortcut: string) {
  const normalize = (token: string) => {
    const raw = physicalKey(token.trim());
    const key = raw.toLowerCase();
    if (/^(command|cmd)or(control|ctrl)$/.test(key)) return mac ? "Super" : "Ctrl";
    if (/^(command|cmd|win)$/.test(key)) return "Super";
    if (key === "option") return "Alt";
    if (key === "control") return "Ctrl";
    return known.get(key) ?? raw;
  };
  const names = shortcut.split("+").map(normalize);
  const key = names.pop() ?? "";
  return { mods: modifiers.filter(m => names.includes(m)), key };
}

export function keyParts(shortcut: string, ru: boolean) {
  const { mods, key } = parseShortcut(shortcut);
  return [...mods, key].map(part => keyName(part, ru));
}

export function fromKeyboard(event: KeyboardEvent) {
  const key = physicalKey(event.code);
  const held = [event.ctrlKey, event.altKey, event.shiftKey, event.metaKey];
  return { mods: modifiers.filter((_, i) => held[i]), key };
}

export const inList = (key: string) => known.get(key.toLowerCase()) === key && !modifiers.includes(key);

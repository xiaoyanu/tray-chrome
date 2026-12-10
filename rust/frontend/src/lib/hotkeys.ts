// Keep the key names in sync with rust/src/hotkey.rs.
const modifiers = ["Ctrl", "Alt", "Shift", "Win"] as const
const namedKeys = {
  Space: "Space", Insert: "Insert", Delete: "Delete", Home: "Home", End: "End",
  PageUp: "PageUp", PageDown: "PageDown",
  ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right",
} as const

export type ShortcutEvent = Pick<KeyboardEvent,
  "code" | "ctrlKey" | "altKey" | "shiftKey" | "metaKey" | "getModifierState">

export function pressedModifiers(event: ShortcutEvent): string[] {
  const altGraph = event.getModifierState("AltGraph")
  const held = [event.ctrlKey || altGraph, event.altKey || altGraph, event.shiftKey, event.metaKey]
  return modifiers.filter((_, index) => held[index])
}

export function keyboardHotkey(event: ShortcutEvent): string | undefined {
  const { code } = event
  const key = /^Key([A-Z])$/.exec(code)?.[1] ?? /^Digit(\d)$/.exec(code)?.[1]
    ?? (/^F([1-9]|1\d|2[0-4])$/.test(code) ? code : undefined)
    ?? (/^Numpad\d$/.test(code) ? code.replace("Numpad", "Num") : undefined)
    ?? (Object.hasOwn(namedKeys, code) ? namedKeys[code as keyof typeof namedKeys] : undefined)
  if (key) return [...pressedModifiers(event), key].join("+")
}

export function isModifierCode(code: string) {
  return /^(Control|Shift|Alt|Meta)(Left|Right)$/.test(code)
}

export function normalizeHotkey(value: string): string | undefined {
  const parts = value.split("+").map(part => part.trim().toUpperCase())
  const key = parts.pop()!
  const functionKey = /^F0*([1-9]|1\d|2[0-4])$/.exec(key)?.[1]
  const mainKey = /^[A-Z0-9]$/.test(key) ? key
    : functionKey ? "F" + functionKey
    : /^NUM\d$/.test(key) ? "Num" + key.slice(-1)
    : Object.values(namedKeys).find(name => name.toUpperCase() === key)
  if (!mainKey) return
  const aliases: Record<string, string> = { CONTROL: "CTRL", WINDOWS: "WIN" }
  const selected = new Set(parts.map(part => aliases[part] ?? part))
  const names = modifiers.filter(name => selected.has(name.toUpperCase()))
  if (names.length === selected.size) return [...names, mainKey].join("+")
}

export function displayHotkey(value: string): string {
  return (normalizeHotkey(value) ?? value).split("+").map(part => part.trim()).join(" + ")
}

export function duplicateSettingsHotkey(enabled: boolean, boss: string, lock: string) {
  const key = normalizeHotkey(boss)
  return Boolean(enabled && key && key === normalizeHotkey(lock))
}

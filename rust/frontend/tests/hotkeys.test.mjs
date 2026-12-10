
import assert from "node:assert/strict"
import test from "node:test"
import { keyboardHotkey, normalizeHotkey } from "../src/lib/hotkeys.ts"

const event = (code, modifiers = {}) => ({
  code, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false,
  getModifierState: key => key === "AltGraph" && Boolean(modifiers.altGraph),
  ...modifiers,
})

test("uses physical codes and canonical modifier order", () => {
  assert.equal(keyboardHotkey(event("Digit1", { key: "!", shiftKey: true })), "Shift+1")
  assert.equal(keyboardHotkey(event("KeyQ", { key: "@", altGraph: true })), "Ctrl+Alt+Q")
  assert.equal(keyboardHotkey(event("KeyX", { key: "Process", isComposing: true })), "X")
  assert.equal(keyboardHotkey(event("Delete", { metaKey: true, ctrlKey: true })), "Ctrl+Win+Delete")
})

test("allows single keys and excludes control keys", () => {
  for (const [code, key] of [["F9", "F9"], ["Space", "Space"], ["Numpad0", "Num0"], ["ArrowLeft", "Left"]]) {
    assert.equal(keyboardHotkey(event(code)), key)
  }
  for (const code of ["Enter", "NumpadEnter", "Tab", "Backspace", "Escape", "AltLeft", "CapsLock", "F25"]) {
    assert.equal(keyboardHotkey(event(code)), undefined)
  }
})

test("normalizes legacy spellings for display and duplicate checks", () => {
  assert.equal(normalizeHotkey(" windows + control + f08 "), "Ctrl+Win+F8")
  assert.equal(normalizeHotkey("NUM9"), "Num9")
  assert.equal(normalizeHotkey("ctrl + CTRL + A"), "Ctrl+A")
  assert.equal(normalizeHotkey("F00"), undefined)
})

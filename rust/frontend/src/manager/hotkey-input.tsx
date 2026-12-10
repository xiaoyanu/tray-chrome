import { RotateCcw, X } from "lucide-react"
import { Fragment, useEffect, useRef, useState } from "react"
import { IconButton } from "@/components/icon-button"
import { inputFrame } from "@/components/ui/input"
import { isModifierCode, keyboardHotkey, normalizeHotkey, pressedModifiers } from "@/lib/hotkeys"
import { message, request, useManagerEvent } from "@/lib/manager"
import { cn } from "@/lib/utils"

const idleHint = "该组合可能被系统或其他程序占用，请尝试其他按键。"
let nextToken = 0
let current: { token: number; stop: (reason?: "blur" | "ended") => void } | undefined

export function stopHotkeyCapture() {
  current?.stop()
}

type HotkeyInputProps = {
  id: string
  name?: string
  value: string
  onValue: (value: string) => void
  reset?: string
  error?: string
}

export function HotkeyInput({ id, name, value, onValue, reset = "", error }: HotkeyInputProps) {
  const control = useRef<HTMLButtonElement>(null)
  const capture = useRef<typeof current>(undefined)
  const [recording, setRecording] = useState(false)
  const [starting, setStarting] = useState(false)
  const [modifiers, setModifiers] = useState<string[]>([])
  const [feedback, setFeedback] = useState("")
  const normalized = normalizeHotkey(value)
  const warning = normalized && !normalized.includes("+")
    ? "没有修饰键的快捷键会在所有程序中占用该按键，可能影响正常输入。" : ""
  const clearLabel = reset ? "恢复默认快捷键" : "清除快捷键"

  useManagerEvent(event => {
    if (event.event === "hotkey_capture_ended" && capture.current?.token === event.token) {
      capture.current.stop("ended")
    }
  })
  useEffect(() => () => capture.current?.stop(), [])

  function begin() {
    if (capture.current) {
      capture.current.stop()
      return
    }
    stopHotkeyCapture()
    control.current?.focus()
    const token = ++nextToken
    let ready = false
    let finishCode: string | undefined
    let systemModifiers = false
    let lastRenew = 0
    let tip: number | undefined

    function suppress(event: KeyboardEvent) {
      event.preventDefault()
      event.stopImmediatePropagation()
    }

    function lostFocus() {
      stop("blur")
    }

    function stop(reason?: "blur" | "ended") {
      if (capture.current?.token !== token) return
      capture.current = undefined
      if (current?.token === token) current = undefined
      window.clearTimeout(tip)
      window.removeEventListener("keydown", keyDown, true)
      window.removeEventListener("keyup", keyUp, true)
      window.removeEventListener("keypress", suppress, true)
      window.removeEventListener("blur", lostFocus)
      window.removeEventListener("pagehide", lostFocus)
      setRecording(false)
      setStarting(false)
      setModifiers([])
      if (reason && systemModifiers && !finishCode) setFeedback(idleHint)
      else if (reason === "ended" && !finishCode) setFeedback("快捷键录制已结束，请重新开始。")
      void request("hotkey_capture", { active: false, token }).catch(() => {})
    }

    function updateHint() {
      window.clearTimeout(tip)
      tip = window.setTimeout(() => setFeedback(idleHint), 4500)
      const now = performance.now()
      if (ready && now - lastRenew > 5000) {
        lastRenew = now
        void request("hotkey_capture", { active: true, token, renew: true }).catch(error => {
          if (capture.current?.token !== token) return
          stop()
          setFeedback(message(error))
        })
      }
    }

    function keyDown(event: KeyboardEvent) {
      const held = pressedModifiers(event)
      if (event.code === "Tab" && held.every(key => key === "Shift")) {
        stop()
        return
      }
      suppress(event)
      if (event.repeat || finishCode) return
      if (event.code === "Escape") {
        setFeedback("")
        finish(event.code)
        return
      }
      setModifiers(held)
      systemModifiers = held.includes("Win") || (held.includes("Ctrl") && held.includes("Alt"))
      if (!ready) return
      setFeedback("")
      updateHint()
      if (event.code === "Backspace" && held.length === 0) {
        onValue(reset)
        finish(event.code)
      } else if (!isModifierCode(event.code)) {
        const value = keyboardHotkey(event)
        if (!value) {
          setFeedback("该按键不支持作为全局快捷键。")
          return
        }
        onValue(value)
        finish(event.code)
      }
    }

    function finish(code: string) {
      // Hold the native pause through keyup so autorepeat cannot trigger the restored binding.
      finishCode = code
      window.clearTimeout(tip)
      setRecording(false)
      setStarting(false)
    }

    function keyUp(event: KeyboardEvent) {
      suppress(event)
      if (finishCode === event.code) {
        stop()
      } else if (!finishCode) {
        setModifiers(pressedModifiers(event))
      }
    }

    setFeedback("")
    setStarting(true)
    capture.current = current = { token, stop }
    window.addEventListener("keydown", keyDown, true)
    window.addEventListener("keyup", keyUp, true)
    window.addEventListener("keypress", suppress, true)
    window.addEventListener("blur", lostFocus)
    window.addEventListener("pagehide", lostFocus)
    void request("hotkey_capture", { active: true, token }).then(() => {
      if (capture.current?.token !== token || finishCode) return
      ready = true
      lastRenew = performance.now()
      setStarting(false)
      setRecording(true)
      updateHint()
    }).catch(error => {
      if (capture.current?.token !== token) return
      stop()
      setFeedback(message(error))
    })
  }

  const keys = recording ? modifiers : value ? (normalized ?? value).split("+").map(key => key.trim()) : []
  const info = [feedback, error, warning].filter(Boolean)
  return (
    <div className="grid min-w-0 gap-1.5">
      {name && <input type="hidden" name={name} value={normalizeHotkey(value)?.replaceAll("+", " + ") ?? value} />}
      <div className="flex min-w-0 items-start gap-1">
        <button type="button" id={id} ref={control} aria-pressed={starting || recording}
          aria-invalid={error ? true : undefined} aria-describedby={id + "-value" + (info.length ? " " + id + "-status" : "")}
          className={cn(inputFrame, "flex min-h-9 flex-wrap items-center gap-x-1.5 gap-y-1 text-left motion-reduce:transition-none")}
          onClick={begin} onBlur={() => capture.current?.stop("blur")}>
          {keys.map(key => <Fragment key={key}>
            <kbd className="rounded border bg-muted px-1.5 py-0.5 text-xs font-medium">{key}</kbd>
            {(key !== keys.at(-1) || recording) && <span aria-hidden="true" className="text-xs text-muted-foreground">+</span>}
          </Fragment>)}
          {(starting || recording || !keys.length) && <span className="text-sm text-muted-foreground">
            {starting ? "正在准备录制…" : recording ? keys.length ? "…" : "请按下快捷键…" : "未设置"}
          </span>}
        </button>
        <IconButton icon={reset ? RotateCcw : X} label={clearLabel} className="size-9 shrink-0"
          onClick={() => {
            capture.current?.stop()
            setFeedback("")
            onValue(reset)
            control.current?.focus()
          }} />
      </div>
      <span id={id + "-value"} className="sr-only">
        {value ? "当前快捷键 " + (normalized ?? value).split("+").join(" + ") : "未设置快捷键"}
      </span>
      <span className="sr-only" aria-live="polite">
        {recording ? "正在录制，请按下快捷键" : ""}
      </span>
      <div id={id + "-status"} aria-live="polite" className="grid gap-1 text-xs leading-relaxed empty:hidden">
        {feedback && <p className="text-muted-foreground">{feedback}</p>}
        {error && <p className="text-destructive">{error}</p>}
        {warning && <p className="text-muted-foreground">{warning}</p>}
      </div>
    </div>
  )
}

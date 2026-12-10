import { Delete, Lock, Minus } from "lucide-react"
import { useEffect, useRef, useState, type CSSProperties } from "react"
import { Button } from "@/components/ui/button"
import { InputOTP } from "@/components/ui/input-otp"
import { WindowResizeEdges } from "@/components/window-resize-edges"
import { send, unlockPrivacy, type PrivacyState } from "@/lib/chrome"

const digits = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"]

export function PrivacyLock({ state }: { state: PrivacyState }) {
  const [pin, setPin] = useState("")
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState("")
  const submitting = useRef(false)
  const input = useRef<HTMLInputElement>(null)
  const feedback = state.privacyFeedback?.[0]
  const wiping = state.privacyRemaining === 0

  useEffect(() => {
    if (feedback === undefined) return
    submitting.current = false
    setPin("")
    setBusy(false)
    requestAnimationFrame(() => input.current?.focus({ preventScroll: true }))
  }, [feedback])

  function changePin(value: string) {
    if (submitting.current || wiping || !/^[0-9]{0,4}$/.test(value)) return
    setError("")
    if (value.length < 4) {
      setPin(value)
      return
    }
    submitting.current = true
    setPin("")
    setBusy(true)
    void unlockPrivacy(value).catch(() => {
      submitting.current = false
      setBusy(false)
      setError("无法验证密码，请重试")
      requestAnimationFrame(() => input.current?.focus({ preventScroll: true }))
    })
  }

  let notice = error || state.privacyFeedback?.[1] || "输入 4 位数字密码解锁"
  if (wiping) notice = state.privacyFeedback?.[1] || "正在清除数据"
  else if (busy) notice = "正在解锁…"

  const style = {
    "--window-padding": state.layout.padding + "px",
    "--window-radius": state.layout.radius + "px",
  } as CSSProperties

  return (
    <div className="window-shell" style={style}>
      <main id="privacy-lock" aria-label="隐私锁定"
        className="window-content privacy-screen grid place-items-center bg-background text-foreground outline-none"
        onContextMenu={event => event.preventDefault()}
        onKeyDown={event => {
          if (event.ctrlKey || event.altKey || event.metaKey) return
          if (!/^[0-9]$/.test(event.key) && event.key !== "Backspace") return
          if (event.repeat) {
            event.preventDefault()
          } else if (event.target !== input.current) {
            event.preventDefault()
            changePin(event.key === "Backspace" ? pin.slice(0, -1) : pin + event.key)
          }
        }}>
        <div id="privacy-drag" data-tauri-drag-region aria-hidden="true"
          className="absolute inset-x-9 top-1.5 z-10 h-4 cursor-grab" />
        <Button type="button" variant="ghost" size="icon" aria-label="收起窗口" title="收起窗口"
          className="absolute top-1 right-1 z-10 size-6" onClick={() => send("privacy_hide")}><Minus /></Button>
        <div className="privacy-panel">
          <h1 className="flex items-center justify-center gap-1.5 font-semibold"><Lock className="size-3.5" />隐私锁定</h1>
          <div key={feedback} className="privacy-dots"
            data-shake={state.animation && feedback !== undefined && !pin ? "" : undefined}>
            <InputOTP ref={input} id="privacy-pin-input" aria-label="四位隐私密码" variant="dots"
              containerClassName="m-auto gap-2.5" value={pin} onChange={changePin}
              disabled={busy || wiping} />
          </div>
          <div className="privacy-keypad" role="group" aria-label="解锁数字键盘" aria-busy={busy}
            onPointerDown={event => { if (event.button === 0) event.preventDefault() }}>
            {digits.map(digit => (
              <Button key={digit} type="button" variant="outline" disabled={busy || wiping}
                className={digit === "0" ? "col-start-2" : undefined}
                onClick={() => changePin(pin + digit)}>{digit}</Button>
            ))}
            <Button type="button" variant="ghost" disabled={busy || wiping} aria-label="退格"
              className="col-start-3" onClick={() => changePin(pin.slice(0, -1))}><Delete /></Button>
          </div>
          <div role="status" aria-live="polite" className="privacy-status grid content-center text-center text-muted-foreground">
            <span className={error || state.privacyFeedback ? "text-destructive" : undefined}>
              {notice}
            </span>
            {state.privacyRemaining !== null && state.privacyRemaining > 0 &&
              <span className="text-destructive">再输错 {state.privacyRemaining} 次将清除所有数据</span>}
          </div>
        </div>
        <WindowResizeEdges />
      </main>
    </div>
  )
}

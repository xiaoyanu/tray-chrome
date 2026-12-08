import { getCurrentWindow } from "@tauri-apps/api/window"
import { Copy, Minus, Square, X } from "lucide-react"
import { useEffect, useState, type ReactNode } from "react"
import { WindowResizeEdges } from "@/components/window-resize-edges"
import appIcon from "../../../../Resources/Ampeross-Ampola-Chrome.256.png"
import "./frame.css"

const host = getCurrentWindow()

function handle(promise: Promise<unknown>) {
  void promise.catch(error => console.error("TrayChrome", error))
}

export function ManagerFrame({ title, children }: { title: string; children: ReactNode }) {
  const [maximized, setMaximized] = useState(false)

  useEffect(() => {
    const sync = () => handle(host.isMaximized().then(value => {
      document.documentElement.toggleAttribute("data-maximized", value)
      setMaximized(value)
    }))
    sync()
    window.addEventListener("resize", sync)
    return () => window.removeEventListener("resize", sync)
  }, [])

  const maximizeTitle = maximized ? "还原窗口" : "最大化窗口"
  return (
    <div id="manager-frame">
      <header className="flex min-w-0 items-stretch border-b bg-card text-xs select-none">
        <div data-tauri-drag-region="deep" className="flex min-w-0 flex-1 items-center gap-2 px-2">
          <img src={appIcon} alt="" draggable={false} className="size-4 shrink-0" />
          <span className="truncate">{title}</span>
        </div>
        <button type="button" className="caption-button" aria-label="最小化窗口" title="最小化窗口"
          onClick={() => handle(host.minimize())}><Minus aria-hidden="true" /></button>
        <button type="button" className="caption-button" aria-label={maximizeTitle} title={maximizeTitle}
          onClick={() => handle(host.toggleMaximize())}>{maximized ? <Copy aria-hidden="true" /> : <Square aria-hidden="true" />}</button>
        <button type="button" className="caption-button caption-close" aria-label="关闭窗口" title="关闭窗口"
          onClick={() => handle(host.close())}><X aria-hidden="true" /></button>
      </header>
      <div className="manager-body min-h-0 min-w-0">{children}</div>
      {!maximized && <WindowResizeEdges />}
    </div>
  )
}

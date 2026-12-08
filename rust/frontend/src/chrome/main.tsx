import { ArrowUpRight, Bookmark, Compass, History } from "lucide-react"
import { getCurrentWindow } from "@tauri-apps/api/window"
import { useState, type CSSProperties } from "react"
import { flushSync } from "react-dom"
import { createRoot } from "react-dom/client"
import { Button } from "@/components/ui/button"
import { action, place, send, type ChromeState } from "@/lib/chrome"
import { FindBar, Navigation } from "./navigation"
import { ControlSheet } from "./sheet"
import { TabStrip } from "./tab-strip"
import { animateVisibility } from "./visibility"
import "@/theme.css"
import "./chrome.css"

const resizeEdges = [
  ["North", "inset-x-3.5 top-0 h-1.5 cursor-ns-resize"],
  ["South", "inset-x-3.5 bottom-0 h-1.5 cursor-ns-resize"],
  ["West", "inset-y-3.5 left-0 w-1.5 cursor-ew-resize"],
  ["East", "inset-y-3.5 right-0 w-1.5 cursor-ew-resize"],
  ["NorthWest", "top-0 left-0 size-3.5 cursor-nwse-resize"],
  ["NorthEast", "top-0 right-0 size-3.5 cursor-nesw-resize"],
  ["SouthWest", "bottom-0 left-0 size-3.5 cursor-nesw-resize"],
  ["SouthEast", "right-0 bottom-0 size-3.5 cursor-nwse-resize"],
] as const

function WindowEdges({ clean }: { clean: boolean }) {
  return (
    <>
      {resizeEdges.map(([direction, placement]) => (
        <div key={direction} data-resize={direction} aria-hidden="true" className={`absolute z-20 ${placement}`}
          onPointerDown={event => {
            if (event.button !== 0) return
            event.preventDefault()
            void getCurrentWindow().startResizeDragging(direction).catch(error => console.error("TrayChrome", error))
          }} />
      ))}
      {clean && <div id="clean-grip" data-tauri-drag-region aria-hidden="true"
        className="absolute top-0 right-1/3 left-1/3 z-20 h-1.5 cursor-grab" />}
    </>
  )
}

function StartPage({ area }: { area: NonNullable<ChromeState["startArea"]> }) {
  return (
    <main id="start-page" tabIndex={-1} style={place(area)} className="start-page">
      <div className="mx-auto grid w-full max-w-[320px] justify-items-center gap-5 px-4 py-5">
        <div className="grid justify-items-center gap-3">
          <div className="grid size-13 place-items-center rounded-2xl bg-primary text-primary-foreground shadow-sm">
            <Compass className="size-7" strokeWidth={1.6} aria-hidden="true" />
          </div>
          <h1 className="text-xl font-semibold tracking-tight">新标签页</h1>
        </div>
        <div className="grid w-full grid-cols-2 gap-2.5">
          {[
            { name: "bookmark_manager", label: "收藏夹", Icon: Bookmark },
            { name: "history", label: "历史记录", Icon: History },
          ].map(({ name, label, Icon }) => (
            <Button key={name} type="button" variant="outline" data-action={name}
              className="h-11 justify-start rounded-lg bg-card px-2.5" onClick={() => action(name)}>
              <Icon className="size-4 text-primary" aria-hidden="true" />
              <span className="min-w-0 flex-1 truncate text-left">{label}</span>
              <ArrowUpRight className="size-3 text-muted-foreground" aria-hidden="true" />
            </Button>
          ))}
        </div>
        <Button id="start-address" type="button" variant="ghost" size="sm"
          className="text-xs text-muted-foreground" onClick={() => action("address")}>
          聚焦地址栏
          <kbd className="rounded border bg-card px-1.5 py-0.5 font-sans text-[11px]">Ctrl + L</kbd>
        </Button>
      </div>
    </main>
  )
}

function BrowserChrome({ state }: { state: ChromeState }) {
  const [surface, setSurface] = useState<HTMLDivElement | null>(null)
  const showTabs = !state.clean && state.tabs.length > 1
  const styles = {
    "--window-padding": state.layout.padding + "px",
    "--window-radius": state.layout.radius + "px",
    "--edge": state.layout.edge + "px",
    "--nav": state.layout.nav + "px",
    "--tabs": state.layout.tabs + "px",
    "--find": state.layout.find + "px",
    "--tab-offset": (showTabs ? state.layout.tabs : 0) + "px",
    "--nav-offset": (state.top && !state.clean ? state.layout.nav : 0) + "px",
  } as CSSProperties
  return (
    <div className="window-shell" style={styles}>
      <div id="window-content" ref={setSurface} className="window-content select-none" data-dock={state.top ? "top" : "bottom"}
        onKeyDown={event => {
          if (event.key === "Escape" && state.sheet && !event.defaultPrevented) {
            event.preventDefault()
            send("dismiss")
          }
        }} onContextMenu={event => {
          if (!(event.target instanceof HTMLInputElement)) event.preventDefault()
        }}>
        {state.startArea && <StartPage area={state.startArea} />}
        {showTabs && <TabStrip tabs={state.tabs} active={state.active} top={state.top} />}
        {!state.clean && <Navigation state={state} surface={surface} />}
        {state.find && <FindBar term={state.findTerm} count={state.findCount} />}
        {state.statusArea && (
          <div id="status" role="status" style={place(state.statusArea)}
            className="absolute truncate rounded-tr-md border bg-card px-2 pt-0.5 text-xs text-muted-foreground">
            {state.status}
          </div>
        )}
        {state.sheet && <ControlSheet key={state.sheetKind} state={state} area={state.sheet} />}
        <WindowEdges clean={state.clean} />
      </div>
    </div>
  )
}

const root = createRoot(document.getElementById("root")!)
window.animateChromeVisibility = animateVisibility
window.renderChrome = state => {
  document.documentElement.classList.toggle("dark", state.dark)
  flushSync(() => root.render(<BrowserChrome state={state} />))
  document.documentElement.dataset.ready = "true"
}
window.focusChrome = id => {
  const target = id === "active-tab"
    ? document.querySelector<HTMLElement>(".tab.active .tab-select")
    : document.getElementById(id)
  target?.focus({ preventScroll: true })
  if (target instanceof HTMLInputElement) target.select()
}
send("ready")

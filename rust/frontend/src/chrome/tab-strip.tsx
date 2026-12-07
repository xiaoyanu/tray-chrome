import { Globe, Plus, X } from "lucide-react"
import { useEffect, useRef, useState } from "react"
import { IconButton } from "@/components/icon-button"
import { Button } from "@/components/ui/button"
import { action, anchor, send, type Tab } from "@/lib/chrome"
import { cn } from "@/lib/utils"

export function TabStrip({ tabs, active, top }: { tabs: Tab[]; active: number | null; top: boolean }) {
  const list = useRef<HTMLDivElement>(null)
  const drag = useRef<{ id: number; start: number; target: number | null } | null>(null)
  const suppressClick = useRef(false)
  const lastWheel = useRef(-Infinity)
  const [target, setTarget] = useState<number | null>(null)

  useEffect(() => {
    list.current?.querySelector(".tab.active")?.scrollIntoView({ block: "nearest", inline: "nearest" })
  }, [active, tabs.length])

  useEffect(() => {
    const element = list.current
    const wheel = (event: WheelEvent) => {
      const delta = event.deltaY || event.deltaX
      if (!delta) return
      event.preventDefault()
      const now = performance.now()
      if (now - lastWheel.current < 150) return
      lastWheel.current = now
      const index = tabs.findIndex(tab => tab.id === active)
      send("switch", { id: tabs[(index + Math.sign(delta) + tabs.length) % tabs.length].id })
    }
    element?.addEventListener("wheel", wheel, { passive: false })
    return () => element?.removeEventListener("wheel", wheel)
  }, [active, tabs])

  function resetDrag() {
    drag.current = null
    setTarget(null)
  }

  return (
    <div id="tabs" className="flex items-center gap-1">
      <div id="tab-list" role="tablist" aria-label="网页标签" ref={list}
        className="flex h-full min-w-0 flex-1 items-center gap-1 overflow-x-auto [scrollbar-width:none]"
        onPointerMove={event => {
          const item = drag.current
          if (!item || Math.abs(event.clientX - item.start) < 6) return
          const hit = document.elementFromPoint(event.clientX, event.clientY)?.closest("[data-tab]")
          const id = Number(hit?.getAttribute("data-tab"))
          item.target = id && id !== item.id ? id : null
          setTarget(item.target)
        }}>
        {tabs.map((tab, index) => {
          const selected = tab.id === active
          const title = tab.title || tab.url || "新标签页"
          return (
            <div key={tab.id} data-tab={tab.id} title={[title, tab.url].filter(Boolean).join("\n")}
              className={cn("tab flex h-7 min-w-0 max-w-52 flex-[1_0_94px] items-center rounded-md border border-transparent text-muted-foreground",
                selected && "active border-border bg-card text-foreground shadow-xs", target === tab.id && "border-ring")}
              onAuxClick={event => {
                if (event.button !== 1) return
                event.preventDefault()
                send("close_tab", { id: tab.id })
              }} onContextMenu={event => {
                event.preventDefault()
                send("tab_menu", { id: tab.id, point: anchor(event.currentTarget, top) })
              }}>
              <Button type="button" variant="ghost" size="xs" role="tab" aria-selected={selected}
                tabIndex={selected ? 0 : -1} className="tab-select h-full min-w-0 flex-1 justify-start pr-0.5 pl-2"
                onClick={() => {
                  if (!suppressClick.current) send("switch", { id: tab.id })
                }} onKeyDown={event => {
                  const positions: Record<string, number> = {
                    ArrowLeft: (index + tabs.length - 1) % tabs.length,
                    ArrowRight: (index + 1) % tabs.length,
                    Home: 0,
                    End: tabs.length - 1,
                  }
                  const next = positions[event.key]
                  if (next === undefined) return
                  event.preventDefault()
                  send("switch", { id: tabs[next].id, focus: true })
                }} onPointerDown={event => {
                  if (event.button !== 0) return
                  drag.current = { id: tab.id, start: event.clientX, target: null }
                  event.currentTarget.setPointerCapture(event.pointerId)
                }} onPointerUp={() => {
                  if (drag.current?.target) {
                    suppressClick.current = true
                    send("reorder", { id: tab.id, target: drag.current.target })
                    setTimeout(() => { suppressClick.current = false }, 0)
                  }
                  resetDrag()
                }} onPointerCancel={resetDrag} onLostPointerCapture={resetDrag}>
                <Globe className={cn("size-3", selected && "text-primary")} aria-hidden="true" />
                <span className="tab-title truncate">{title}</span>
              </Button>
              <IconButton icon={X} label={"关闭 " + title} size="icon-xs"
                className="tab-close mr-0.5 size-5 [&_svg]:size-3" onClick={() => send("close_tab", { id: tab.id })} />
            </div>
          )
        })}
      </div>
      <IconButton id="new-tab" icon={Plus} label="新建标签页 (Ctrl+T)" className="size-7"
        data-action="new" onClick={() => action("new")} />
    </div>
  )
}

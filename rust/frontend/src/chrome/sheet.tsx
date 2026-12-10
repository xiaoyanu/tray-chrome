import {
  ArrowUpRight, Bookmark, ChevronDown, ChevronUp, History, Lock, Minus, Moon, Network,
  PanelBottom, Pin, Plus, Scan, Search, Settings, Smartphone, X, ZoomIn, type LucideIcon,
} from "lucide-react"
import { useLayoutEffect, useRef, useState } from "react"
import { IconButton } from "@/components/icon-button"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Separator } from "@/components/ui/separator"
import { Slider } from "@/components/ui/slider"
import { action, anchor, place, send, type BrowserState, type Rectangle } from "@/lib/chrome"
import { BookmarksPanel } from "./bookmarks-panel"

type MenuItem = { name: string; label: string; icon: LucideIcon; checked?: boolean; detail?: string }

function MoreMenu({ state }: { state: BrowserState }) {
  const content = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    const menu = content.current!
    const sheet = menu.closest("section")!
    const measure = () => {
      const { borderTopWidth, borderBottomWidth } = getComputedStyle(sheet)
      const height = menu.getBoundingClientRect().height + parseFloat(borderTopWidth) + parseFloat(borderBottomWidth)
      send("more_height", { height })
    }
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(menu)
    return () => observer.disconnect()
  }, [])

  const items: MenuItem[] = [
    { name: "new", label: "新建标签页", icon: Plus },
    { name: "bookmarks", label: "收藏夹", icon: Bookmark },
    { name: "history", label: "历史记录", icon: History },
    { name: "find", label: "页内查找", icon: Search },
    { name: "pin", label: "窗口置顶", icon: Pin, checked: state.pinned },
    { name: "opacity", label: "窗口透明度", icon: Scan },
    { name: "zoom", label: "网页缩放", icon: ZoomIn, detail: state.zoom + "%" },
    { name: "clean", label: "极简模式", icon: Scan },
    { name: "lock", label: "锁定并穿透", icon: Lock },
    { name: "theme", label: "深色模式", icon: Moon, checked: state.dark },
    { name: "ua", label: "手机模式", icon: Smartphone, checked: state.mobile },
    { name: "address_position", label: state.top ? "地址栏移到底部" : "地址栏移到顶部", icon: state.top ? ChevronDown : ChevronUp },
    { name: "browser", label: "外部浏览器", icon: ArrowUpRight },
    { name: "proxy", label: state.proxyPending ? "代理待生效" : "代理", icon: Network },
    { name: "settings", label: "设置", icon: Settings },
    { name: "hide", label: "收起窗口", icon: PanelBottom },
  ]
  const quick = items.filter(item => state.quick.includes(item.name))
  const others = items.filter(item => !state.quick.includes(item.name))

  function commands(entries: MenuItem[], shortcuts: boolean) {
    return entries.map(({ name, label, icon: Icon, checked, detail }) => (
      <Button key={name} type="button" variant={shortcuts ? "secondary" : "ghost"} size="sm"
        data-action={name} title={detail ? label + " " + detail : label} aria-pressed={checked}
        className={shortcuts
          ? "h-11 min-w-0 flex-col gap-0.5 rounded-lg border border-transparent px-1 text-[11px] hover:border-primary/50 hover:bg-accent hover:text-accent-foreground aria-pressed:border-primary aria-pressed:bg-primary aria-pressed:text-primary-foreground"
          : "min-w-0 justify-start gap-2 px-2 text-[12px] aria-pressed:bg-accent aria-pressed:text-accent-foreground"}
        onClick={event => {
          if (name === "proxy") {
            send("proxy_menu", { point: anchor(event.currentTarget, state.top) })
          } else action(name)
        }}>
        <Icon className={shortcuts ? (checked ? "size-4" : "size-4 text-primary") : "size-3.5 text-muted-foreground"} aria-hidden="true" />
        <span className="min-w-0 truncate">{label}</span>
        {detail && !shortcuts && <span className="ml-auto text-[11px] tabular-nums text-muted-foreground">{detail}</span>}
      </Button>
    ))
  }

  return (
    <div className="more-scroll">
      <div id="menu" ref={content} aria-label="更多操作" className="p-2.5">
        {quick.length > 0 && (
          <div role="group" aria-label="快捷操作" className="mb-2">
            <div className="mb-1.5 px-0.5 text-[11px] font-medium text-muted-foreground">快捷操作</div>
            <div className="grid grid-cols-3 gap-1.5">{commands(quick, true)}</div>
            <Separator className="mt-2" />
          </div>
        )}
        <div role="group" aria-label="其他操作" className="grid grid-cols-2 gap-x-0.5">{commands(others, false)}</div>
      </div>
    </div>
  )
}

function OpacityPanel({ opacity }: { opacity: number }) {
  const [value, setValue] = useState<number | null>(null)
  return (
    <section id="opacity-panel" aria-label="窗口透明度" className="px-3 py-1.5">
      <header className="mb-1 flex items-center gap-2">
        <span className="flex-1 text-[13px] font-medium">窗口透明度</span>
        <output id="opacity-value" className="text-xs tabular-nums text-primary">{value ?? opacity}%</output>
        <IconButton icon={X} size="icon-xs" label="关闭透明度" data-dismiss onClick={() => send("dismiss")} />
      </header>
      <Slider id="opacity-control" thumbId="opacity-slider" thumbLabel="窗口透明度" className="h-6"
        value={[value ?? opacity]}
        onValueChange={([next]) => {
          setValue(next)
          send("opacity", { value: next, commit: false })
        }} onValueCommit={([next]) => {
          setValue(null)
          send("opacity", { value: next, commit: true })
        }} />
    </section>
  )
}

function ZoomPanel({ zoom }: { zoom: string }) {
  const [draft, setDraft] = useState<{ value: string; previous: string } | null>(null)
  const value = draft?.previous === zoom ? draft.value : zoom
  return (
    <form id="zoom-panel" aria-label="网页缩放" className="px-2.5 py-1.5" onSubmit={event => {
      event.preventDefault()
      send("zoom", { value })
    }}>
      <header className="mb-1 flex items-center gap-2">
        <label htmlFor="zoom-input" className="flex-1 text-[13px] font-medium">网页缩放</label>
        <IconButton icon={X} size="icon-xs" label="关闭缩放" data-dismiss onClick={() => send("dismiss")} />
      </header>
      <div className="flex items-center justify-center gap-1">
        <IconButton icon={Minus} size="icon-xs" label="缩小" data-action="zoom_out" onClick={() => action("zoom_out")} />
        <div className="flex w-20 min-w-0 items-center rounded-md border bg-background pr-2 text-xs text-muted-foreground focus-within:border-ring focus-within:ring-1 focus-within:ring-ring">
          <Input id="zoom-input" inputMode="decimal" maxLength={10} value={value}
            className="h-7 rounded-none border-0 px-1 text-right text-xs text-foreground tabular-nums shadow-none focus-visible:ring-0 dark:bg-transparent"
            onChange={event => setDraft({ value: event.target.value, previous: zoom })} />
          <span aria-hidden="true">%</span>
        </div>
        <IconButton icon={Plus} size="icon-xs" label="放大" data-action="zoom_in" onClick={() => action("zoom_in")} />
        <Button type="button" size="xs" variant="secondary" className="ml-2" data-action="zoom_reset" onClick={() => action("zoom_reset")}>重置</Button>
      </div>
    </form>
  )
}

export function ControlSheet({ state, area }: { state: BrowserState; area: Rectangle }) {
  const more = state.sheetKind === "more"
  const closing = more && state.moreClosing !== null
  return (
    <section id="sheet" style={place(area)} className="absolute overflow-hidden rounded-lg border bg-card"
      data-more={more ? (closing ? "closing" : state.moreMeasured ? "open" : "measuring") : undefined}
      data-animate={state.animation ? "" : undefined}
      inert={more && (closing || !state.moreMeasured)}
      onTransitionEnd={event => {
        if (closing && event.target === event.currentTarget && event.propertyName === "opacity") {
          send("more_closed", { id: state.moreClosing })
        }
      }}>
      <div className="sheet-content" key={state.sheetKind}>
        {more && <MoreMenu state={state} />}
        {state.bookmarks && <BookmarksPanel entries={state.bookmarks} fromMore={state.moreOpen} />}
        {state.sheetKind === "opacity" && <OpacityPanel opacity={state.opacity} />}
        {state.sheetKind === "zoom" && <ZoomPanel zoom={state.zoom} />}
      </div>
    </section>
  )
}

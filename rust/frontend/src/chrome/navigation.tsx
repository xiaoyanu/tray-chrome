import { ArrowLeft, ArrowRight, ChevronDown, ChevronUp, Ellipsis, Globe, GripVertical, RotateCw, Search, X } from "lucide-react"
import { useEffect, useState } from "react"
import { IconButton } from "@/components/icon-button"
import { Input } from "@/components/ui/input"
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select"
import { action, anchor, send, type BrowserState } from "@/lib/chrome"
import { searchEngines, type SearchEngine } from "@/lib/search-engines"

export function Navigation({ state, surface }: { state: BrowserState; surface: HTMLDivElement | null }) {
  const [draft, setDraft] = useState<{ id: number | null; value: string } | null>(null)
  const [engine, setEngine] = useState<SearchEngine | null>(null)
  useEffect(() => setEngine(null), [state.searchEngine])
  const value = draft && draft.id === state.active ? draft.value : state.url
  const moreOpen = Boolean(state.sheet) && state.moreOpen

  function submit(newTab: boolean) {
    const trimmed = value.trim()
    if (!trimmed) return
    setDraft(null)
    send("navigate", { value: trimmed, engine: state.startArea ? engine : null, newTab })
  }

  return (
    <div id="navigation" role="toolbar" aria-label="网页导航" className="flex items-center gap-1">
      <IconButton id="grip" icon={GripVertical} label="拖动窗口，右键调整大小"
        data-tauri-drag-region="deep"
        className="w-5 cursor-grab text-muted-foreground active:cursor-grabbing"
        onPointerDown={event => {
          if (event.button !== 2) return
          event.preventDefault()
          send("resize_grip")
        }} />
      {([
        ["back", "后退 (Alt+←)", ArrowLeft, state.back],
        ["forward", "前进 (Alt+→)", ArrowRight, state.forward],
      ] as const).map(([name, label, Icon, enabled]) => (
        <span key={name} onContextMenu={event => {
          event.preventDefault()
          send("history_menu", { forward: name === "forward", point: anchor(event.currentTarget, state.top) })
        }}>
          <IconButton id={name} icon={Icon} label={label} disabled={!enabled}
            className="w-7" onClick={() => action(name)} />
        </span>
      ))}
      <form id="address-form"
        className="flex h-9 min-w-0 flex-1 items-center gap-1 rounded-xl border bg-card px-1 shadow-xs focus-within:border-ring/70 focus-within:ring-2 focus-within:ring-ring/20"
        onSubmit={event => {
          event.preventDefault()
          submit(false)
        }}>
        {state.startArea
          ? <Select value={engine ?? state.searchEngine} onValueChange={value => setEngine(value as SearchEngine)}>
              <SelectTrigger id="search-engine" aria-label="搜索引擎" size="sm"
                className="w-[66px] shrink-0 gap-1 border-0 bg-transparent px-1.5 text-xs shadow-none min-[330px]:w-[74px] [&>svg]:size-3">
                <SelectValue />
              </SelectTrigger>
              <SelectContent container={surface} collisionBoundary={surface}
                side={state.top ? "bottom" : "top"} align="start" collisionPadding={8}>
                {searchEngines.map(([id, label]) => <SelectItem key={id} value={id}>{label}</SelectItem>)}
              </SelectContent>
            </Select>
          : <Globe className="ml-1.5 size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />}
        <Input id="address" aria-label="地址栏" placeholder="搜索或输入网址" autoComplete="off" spellCheck={false}
          value={value}
          className="h-8 min-w-0 rounded-none border-0 bg-transparent px-0 text-[13px] shadow-none focus-visible:ring-0 dark:bg-transparent"
          onChange={event => setDraft({ id: state.active, value: event.target.value })}
          onKeyDown={event => {
            if (event.key !== "Enter" || !event.altKey || event.ctrlKey || event.metaKey ||
              event.shiftKey || event.nativeEvent.isComposing) return
            event.preventDefault()
            if (!event.repeat) submit(true)
          }}
          onFocus={() => send("address_focus", { focused: true })}
          onBlur={() => {
            setDraft(null)
            send("address_focus", { focused: false })
          }} />
        <IconButton id="reload" icon={RotateCw} label="刷新 (Ctrl+R)" size="icon-xs"
          disabled={state.active === null} onClick={() => action("refresh")}
          className={state.loading ? "text-primary [&_svg]:motion-safe:animate-spin" : "text-muted-foreground"} />
      </form>
      <IconButton id="more" icon={Ellipsis} label="更多" aria-controls={moreOpen ? (state.bookmarks ? "bookmarks-panel" : "menu") : undefined}
        aria-expanded={moreOpen} className="aria-expanded:bg-accent aria-expanded:text-accent-foreground"
        onClick={() => action("more")} onKeyDown={event => {
          if (event.key !== "ArrowDown" || !moreOpen) return
          event.preventDefault()
          document.querySelector<HTMLButtonElement>("#menu button")?.focus()
        }} />
    </div>
  )
}

export function FindBar({ term, count }: { term: string; count: string }) {
  const [value, setValue] = useState(term)
  return (
    <form id="find-bar" role="search" className="flex items-center gap-1 rounded-md bg-chrome px-1.5"
      onSubmit={event => event.preventDefault()}>
      <Search className="ml-1 size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
      <Input id="find" aria-label="在页面中查找" placeholder="在页面中查找" maxLength={512} autoComplete="off"
        className="h-8 min-w-0 border-transparent px-1.5 text-[13px] shadow-none dark:bg-transparent" value={value}
        onChange={event => {
          setValue(event.target.value)
          send("find", { value: event.target.value })
        }}
        onKeyDown={event => {
          if (event.key !== "Enter") return
          event.preventDefault()
          action(event.shiftKey ? "find_prev" : "find_next")
        }} />
      <output id="find-count" htmlFor="find" aria-live="polite" className="shrink-0 text-xs tabular-nums text-muted-foreground">
        {count}
      </output>
      <IconButton icon={ChevronUp} label="上一个 (Shift+F3)" size="icon-xs" data-action="find_prev" onClick={() => action("find_prev")} />
      <IconButton icon={ChevronDown} label="下一个 (F3)" size="icon-xs" data-action="find_next" onClick={() => action("find_next")} />
      <IconButton icon={X} label="关闭查找 (Esc)" size="icon-xs" data-action="find_close" onClick={() => action("find_close")} />
    </form>
  )
}

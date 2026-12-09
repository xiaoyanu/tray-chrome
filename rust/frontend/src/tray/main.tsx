import "@/theme.css"
import "./tray.css"
import { invoke } from "@tauri-apps/api/core"
import { useLayoutEffect, useRef, useState, type ComponentProps, type KeyboardEvent } from "react"
import { flushSync } from "react-dom"
import { createRoot } from "react-dom/client"
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuPortal,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import { observeMenuLayout, type MenuRect } from "./layout"

type TrayCommand = {
  kind: "command"
  id: number
  label: string
  mnemonic?: string
  checked?: boolean
  bookmark?: boolean
  disabled?: boolean
}

type TrayItem = { kind: "separator" } | { kind: "submenu"; label: string; items: TrayItem[] } | TrayCommand
type MenuPoint = { x: number; y: number }
type TrayState = MenuPoint & { generation: number; radius: number; dark: boolean; above: boolean | null; animation: boolean; items: TrayItem[] }
type BookmarkMenu = MenuPoint & { id: number }
type Operation = "open" | "edit" | "delete"
type Selection = { type: "select"; id: number; operation: Operation }
type Dismiss = { type: "dismiss" }
type Request =
  | { type: "ready" }
  | { type: "closed"; generation: number }
  | { type: "layout"; generation: number; rects: MenuRect[] }
  | ((Selection | Dismiss) & { generation: number })

declare global {
  interface Window {
    renderTrayMenu: (state: TrayState | null) => void
    showTrayMenu: (generation: number) => void
    closeTrayMenu: (generation: number) => void
    setTrayRadius: (radius: number) => void
  }
}

function send(request: Request) {
  return invoke<void>("tray_menu_request", { request })
}

function reportError(error: unknown) {
  console.error("TrayChrome tray menu", error)
}

function MenuItems({ items, select, showBookmark }: {
  items: TrayItem[]
  select: (id: number, operation: Operation) => void
  showBookmark: (menu: BookmarkMenu) => void
}) {
  return items.map((item, index) => {
    if (item.kind === "separator") return <DropdownMenuSeparator key={index} />

    const label = <span className="tray-menu-label">{item.label}</span>
    if (item.kind === "submenu") {
      return (
        <DropdownMenuSub key={index}>
          <DropdownMenuSubTrigger className="pl-8" textValue={item.label}>{label}</DropdownMenuSubTrigger>
          <DropdownMenuPortal>
            <DropdownMenuSubContent className="tray-menu" aria-label={item.label} aria-labelledby={undefined}
              collisionPadding={5} sticky="always" sideOffset={-1} hideWhenDetached loop>
              <MenuItems items={item.items} select={select} showBookmark={showBookmark} />
            </DropdownMenuSubContent>
          </DropdownMenuPortal>
        </DropdownMenuSub>
      )
    }

    const props: ComponentProps<typeof DropdownMenuItem> = {
      disabled: item.disabled,
      textValue: item.label,
      "aria-keyshortcuts": item.mnemonic,
      onSelect(event) {
        event.preventDefault()
        select(item.id, "open")
      },
      onPointerUp(event) {
        // Radix can convert pointer-up into a click when a press started on another row.
        if (event.button !== 0) event.preventDefault()
      },
      onMouseDown(event) {
        if (event.button === 1) event.preventDefault()
      },
      onContextMenu(event) {
        event.preventDefault()
        if (item.disabled) return
        if (item.bookmark) showBookmark({ id: item.id, x: event.clientX, y: event.clientY })
        else select(item.id, "open")
      },
      onAuxClick(event) {
        if (event.button === 1 && item.bookmark && !item.disabled) select(item.id, "delete")
      },
      children: (
        <>
          {label}
          {item.mnemonic && <span className="shrink-0" aria-hidden="true">(<u>{item.mnemonic}</u>)</span>}
        </>
      ),
    }
    return item.checked === undefined
      ? <DropdownMenuItem key={index} className="pl-8" {...props} />
      : <DropdownMenuCheckboxItem key={index} checked={item.checked} {...props} />
  })
}

function Popup({ point, name, side, generation, onDismiss, children, ...props }:
  Pick<ComponentProps<typeof DropdownMenuContent>, "children" | "onKeyDown"> & {
    point: MenuPoint
    name: string
    side: "top" | "bottom"
    generation: number
    onDismiss: () => void
  }) {
  useLayoutEffect(() => observeMenuLayout(rects => {
    void send({ type: "layout", generation, rects }).catch(reportError)
  }), [generation])

  return (
    <DropdownMenu open modal={false} onOpenChange={open => {
      // The native host handles loss of focus from the WebView itself.
      if (!open && document.hasFocus()) onDismiss()
    }}>
      <DropdownMenuTrigger disabled aria-hidden="true" className="tray-menu-anchor"
        style={{
          left: `clamp(5px, ${point.x}px, 100vw - 5px)`,
          top: `clamp(5px, ${point.y}px, 100vh - 5px)`,
        }} />
      <DropdownMenuContent className="tray-menu" aria-label={name} aria-labelledby={undefined} loop
        side={side} align="start" collisionPadding={5} sticky="always" sideOffset={0}
        onPointerDownOutside={event => {
          if (event.detail.originalEvent.button === 2) {
            event.preventDefault()
            onDismiss()
          }
        }}
        onCloseAutoFocus={event => event.preventDefault()} {...props}>
        {children}
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

function TrayMenu({ state }: { state: TrayState }) {
  const [bookmark, showBookmark] = useState<BookmarkMenu | null>(null)
  const selecting = useRef(false)
  const { generation, items } = state

  function select(id: number, operation: Operation) {
    if (selecting.current) return
    selecting.current = true
    void send({ type: "select", id, operation, generation }).catch(error => {
      selecting.current = false
      reportError(error)
    })
  }

  function dismiss() {
    if (!selecting.current) void send({ type: "dismiss", generation }).catch(reportError)
  }

  function onMnemonic(event: KeyboardEvent<HTMLDivElement>) {
    if (!event.currentTarget.contains(event.target as Node) || event.ctrlKey || event.metaKey ||
        event.nativeEvent.isComposing || event.key.length !== 1) return
    const key = event.key.toLowerCase()
    const item = items.find(entry => entry.kind === "command" && !entry.disabled &&
      entry.mnemonic?.toLowerCase() === key)
    if (item?.kind === "command") {
      event.preventDefault()
      select(item.id, "open")
    }
  }

  return (
    <Popup key={bookmark ? "bookmark" : "tray"} generation={generation} point={bookmark ?? state}
      name={bookmark ? "书签操作" : state.above === null ? "托盘菜单" : "代理"} onDismiss={dismiss}
      side={!bookmark && state.above ? "top" : "bottom"}
      onKeyDown={bookmark ? undefined : onMnemonic}>
      {bookmark
        ? (["edit", "delete"] as const).map(operation => (
          <DropdownMenuItem key={operation} className="pl-8" onSelect={event => {
            event.preventDefault()
            select(bookmark.id, operation)
          }}>{operation === "edit" ? "编辑" : "删除"}</DropdownMenuItem>
        ))
        : <MenuItems items={items} select={select} showBookmark={showBookmark} />}
    </Popup>
  )
}

const root = createRoot(document.getElementById("root")!)
const html = document.documentElement
let generation: number | undefined
document.addEventListener("animationend", event => {
  if (event.animationName === "tray-exit" && html.dataset.trayPhase === "closing" &&
      generation !== undefined &&
      (event.target as Element).matches('.tray-menu[data-slot="dropdown-menu-content"]')) {
    void send({ type: "closed", generation }).catch(reportError)
  }
})
document.addEventListener("contextmenu", event => event.preventDefault())
window.setTrayRadius = radius => {
  document.documentElement.style.setProperty("--tray-menu-radius", radius + "px")
}
window.renderTrayMenu = state => {
  generation = state?.generation
  html.toggleAttribute("data-tray-animate", state?.animation === true)
  if (state) {
    html.dataset.trayPhase = "pending"
    html.classList.toggle("dark", state.dark)
    window.setTrayRadius(state.radius)
  } else {
    delete html.dataset.trayPhase
  }
  flushSync(() => root.render(state && <TrayMenu key={state.generation} state={state} />))
}
window.showTrayMenu = id => {
  if (generation === id && html.dataset.trayPhase === "pending") html.dataset.trayPhase = "shown"
}
window.closeTrayMenu = id => {
  if (generation !== id) return
  document.querySelectorAll<HTMLElement>(".tray-menu").forEach(menu => {
    menu.style.setProperty("--tray-exit-opacity", getComputedStyle(menu).opacity)
  })
  html.dataset.trayPhase = "closing"
}
void send({ type: "ready" }).catch(reportError)

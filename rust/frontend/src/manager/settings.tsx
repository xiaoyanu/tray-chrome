import {
  AppWindow, Bookmark, FileCode2, Globe, Info, Keyboard, LayoutGrid, Lock, Palette, Shield, type LucideIcon,
} from "lucide-react"
import { createRef, useEffect, useRef, useState } from "react"
import { Button } from "@/components/ui/button"
import { Label } from "@/components/ui/label"
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select"
import { duplicateSettingsHotkey } from "@/lib/hotkeys"
import { ManagerError, message, request, useManagerEvent, type SettingsTab } from "@/lib/manager"
import { PanelHeading, Status, useFeedback, type Feedback } from "./common"
import { useEditor } from "./editor"
import { stopHotkeyCapture } from "./hotkey-input"
import { IconCrop } from "./icon-crop"
import { Scripts } from "./scripts"
import { PrivacySettingsPage } from "./privacy-settings"
import { AboutSettings, AdsSettings, AppearanceSettings, BrowserSettings, HotkeysSettings, WindowSettings } from "./settings-pages"
import {
  changesFor, mergeSettings, settingsFrom, type EditField, type EditorState, type SettingPage, type SettingsDraft, type SettingsResponse,
} from "./settings-state"

const pages: Record<SettingsTab, { label: string; icon: LucideIcon }> = {
  window: { label: "窗口设置", icon: AppWindow },
  appearance: { label: "外观设置", icon: Palette },
  browser: { label: "浏览器设置", icon: Globe },
  ads: { label: "广告拦截", icon: Shield },
  hotkeys: { label: "快捷键", icon: Keyboard },
  privacy: { label: "隐私模式", icon: Lock },
  scripts: { label: "用户脚本", icon: FileCode2 },
  about: { label: "关于", icon: Info },
}
const links = [
  { id: "bookmarks", label: "收藏夹", icon: Bookmark },
  { id: "groups", label: "App 组", icon: LayoutGrid },
]
const preferences: SettingsTab[] = ["window", "appearance", "browser", "ads", "hotkeys", "privacy"]
const resources: SettingsTab[] = ["scripts", "about"]

export function Settings({ initial }: { initial: SettingsTab }) {
  const { show } = useEditor()
  const { run, feedback, setFeedback } = useFeedback()
  const [tab, setTab] = useState(initial)
  const [snapshot, setSnapshot] = useState<EditorState>()
  const [busy, setBusy] = useState(true)
  const [hotkeyErrors, setHotkeyErrors] = useState<Partial<Record<"boss" | "lock", string>>>({})
  const [proxyFeedback, setProxyFeedback] = useState<Feedback>()
  const [iconTarget, targetIcon] = useState(0)
  const applying = useRef(true)
  const main = useRef<HTMLElement>(null)

  useEffect(() => {
    run(async () => {
      try { setSnapshot(settingsFrom(await request<SettingsResponse>("settings_get"))) }
      finally {
        applying.current = false
        setBusy(false)
      }
    })
  }, [])

  function choose(next: SettingsTab, icon = false) {
    if (!icon) main.current?.scrollTo(0, 0)
    setTab(next)
    if (icon) targetIcon(value => value + 1)
  }

  useEffect(() => {
    if (iconTarget && tab === "appearance" && snapshot) {
      const container = main.current
      const section = document.getElementById("icon-settings")
      if (container && section) {
        const viewportTop = container.getBoundingClientRect().top + container.clientTop
        const viewportBottom = viewportTop + container.clientHeight
        const { top, bottom, height } = section.getBoundingClientRect()
        if (top < viewportTop && bottom <= viewportBottom) {
          const offset = height <= container.clientHeight ? top - viewportTop : bottom - viewportBottom
          container.scrollTo({ top: Math.floor(container.scrollTop + offset) })
        } else if (bottom > viewportBottom && top >= viewportTop) {
          const offset = height <= container.clientHeight ? bottom - viewportBottom : top - viewportTop
          container.scrollTo({ top: Math.ceil(container.scrollTop + offset) })
        }
      }
      targetIcon(0)
    }
  }, [iconTarget, tab, snapshot])

  function merge<K extends SettingPage>(page: K, next: Partial<SettingsDraft[K]>) {
    setSnapshot(current => current ? mergeSettings(current, page, next) : current)
  }

  useManagerEvent(event => {
    switch (event.event) {
      case "theme_changed": merge("appearance", { dark: event.dark }); break
      case "corners_changed": merge("appearance", { rounded: event.rounded, radius: String(event.radius) }); break
      case "settings_tab": choose(event.tab, event.icon); break
      case "icon_settings": choose("appearance", true); break
      case "ad_toggled": merge("ads", { enabled: event.enabled }); break
      case "proxy_toggled":
        setProxyFeedback(undefined)
        merge("browser", { enabled: event.enabled, pending: event.pending })
        break
      case "opacity_changed": merge("appearance", { opacity: event.value }); break
      case "hotkeys_changed": merge("hotkeys", event.settings); break
    }
  })

  const edit: EditField = (page, field, value) => {
    if (page === "hotkeys" && field !== "pause") setHotkeyErrors({})
    setSnapshot(current => current && {
      ...current,
      draft: { ...current.draft, [page]: { ...current.draft[page], [field]: value } },
    })
  }

  async function save(close = false) {
    stopHotkeyCapture()
    if (applying.current || !snapshot) return false
    const { enabled, boss, lock } = snapshot.draft.hotkeys
    const changes = changesFor(snapshot)
    if (changes.hotkeys && duplicateSettingsHotkey(enabled, boss, lock)) {
      choose("hotkeys")
      setFeedback(undefined)
      return false
    }
    setHotkeyErrors({})
    applying.current = true
    setBusy(true)
    try {
      if (Object.keys(changes).length) {
        setSnapshot(settingsFrom(await request<SettingsResponse>("settings_save", changes)))
        setProxyFeedback(undefined)
      }
      setFeedback({ text: "设置已保存。" })
      if (close) await request("close_settings")
      return true
    } catch (error) {
      if (error instanceof ManagerError && (error.field === "boss" || error.field === "lock" || error.field === "both")) {
        const fields = error.field === "both" ? { boss: error.message, lock: error.message } : { [error.field]: error.message }
        setHotkeyErrors(fields)
        setFeedback(undefined)
        choose("hotkeys")
      } else {
        setFeedback({ text: message(error), error: true })
      }
      return false
    } finally {
      applying.current = false
      setBusy(false)
    }
  }

  async function pickIcon() {
    const file = await request<string | { path: string; image: string } | null>("pick_icon")
    if (!file) return
    if (typeof file === "string") {
      edit("appearance", "icon", { name: "custom", path: file, crop: null })
      return
    }
    const image = new Image()
    image.src = file.image
    await image.decode()
    const preview = createRef<HTMLCanvasElement>()
    show({
      title: "裁剪图标", confirm: "使用裁剪图标",
      content: <IconCrop image={image} preview={preview} />,
      submit: () => {
        const crop = preview.current?.toDataURL("image/png").split(",")[1]
        if (!crop) throw new Error("无法生成图标。")
        edit("appearance", "icon", { name: "custom", path: file.path, crop })
      },
    })
  }

  function pageLink(name: SettingsTab) {
    const { label, icon: Icon } = pages[name]
    return (
      <Button key={name} id={name + "-tab"} type="button" variant="ghost"
        aria-current={tab === name ? "page" : undefined}
        className="w-full justify-start gap-2.5 px-2.5 text-[13px] text-muted-foreground aria-[current=page]:bg-accent aria-[current=page]:text-accent-foreground"
        onClick={() => choose(name)}><Icon aria-hidden="true" />{label}</Button>
    )
  }

  const draft = snapshot?.draft
  const page = pages[tab]
  return (
    <div className="manager-settings grid h-full min-w-0 grid-rows-[auto_minmax(0,1fr)_auto] min-[600px]:grid-rows-[minmax(0,1fr)_auto]">
      <aside className="border-b bg-chrome py-2.5 min-[600px]:row-span-2 min-[600px]:overflow-y-auto min-[600px]:border-r min-[600px]:border-b-0 min-[600px]:pt-4">
        <nav id="nav" aria-label="设置栏目" className="hidden min-[600px]:grid">
          <div className="mb-1.5 px-2.5 text-[11px] font-medium text-muted-foreground">偏好设置</div>
          {preferences.map(pageLink)}
          <div className="mt-4 mb-1.5 px-2.5 text-[11px] font-medium text-muted-foreground">管理</div>
          {links.map(({ id, label, icon: Icon }) => (
            <Button key={id} type="button" data-feature={id} variant="ghost"
              className="justify-start gap-2.5 px-2.5 text-[13px] text-muted-foreground"
              onClick={() => run(() => request("feature", { name: id }))}><Icon aria-hidden="true" />{label}</Button>
          ))}
          {resources.map(pageLink)}
        </nav>
        <div className="flex items-center justify-between gap-2 min-[600px]:hidden">
          <Label htmlFor="section-picker">设置栏目</Label>
          <Select value={tab} onValueChange={value => {
            if (value.startsWith("feature:")) run(() => request("feature", { name: value.slice(8) }))
            else choose(value as SettingsTab)
          }}>
            <SelectTrigger id="section-picker" size="sm"><SelectValue /></SelectTrigger>
            <SelectContent align="end">
              {[...preferences, ...resources].map(name => <SelectItem key={name} value={name}>{pages[name].label}</SelectItem>)}
              {links.map(({ id, label }) => <SelectItem key={id} value={"feature:" + id}>{label}</SelectItem>)}
            </SelectContent>
          </Select>
        </div>
      </aside>
      <div className="manager-settings-content min-h-0 min-w-0">
        <main ref={main} className="h-full overflow-y-auto [scrollbar-width:thin]">
          <div className="mx-auto grid min-w-0 max-w-3xl gap-4 px-3.5 py-4 min-[600px]:px-6 min-[600px]:py-5">
            <PanelHeading title={page.label} icon={page.icon} />
            <div hidden={tab !== "scripts"}><Scripts /></div>
            <AboutSettings active={tab === "about"} />
            {tab === "privacy" && <PrivacySettingsPage />}
            {draft && tab !== "scripts" && tab !== "about" && tab !== "privacy" && <form id={tab === "ads" ? "ad-settings" : tab + "-settings"}
              className="relative grid min-w-0 gap-3"
              inert={busy} onSubmit={event => {
                event.preventDefault()
                run(() => save())
              }}>
              {tab === "window" && <WindowSettings draft={draft.window} edit={edit} />}
              {tab === "appearance" && <AppearanceSettings draft={draft.appearance} edit={edit} pickIcon={pickIcon} run={run} />}
              {tab === "browser" && <BrowserSettings draft={draft.browser} edit={edit} feedback={proxyFeedback}
                restart={() => run(async () => {
                  if (!await save()) return
                  try { await request("proxy_restart") }
                  catch (error) { setProxyFeedback({ text: message(error), error: true }) }
                })} />}
              {tab === "ads" && <AdsSettings draft={draft.ads} edit={edit} run={run} />}
              {tab === "hotkeys" && <HotkeysSettings draft={draft.hotkeys} edit={edit} errors={hotkeyErrors} />}
              <button type="submit" className="sr-only" tabIndex={-1}>应用设置</button>
            </form>}
          </div>
        </main>
      </div>
      <footer id="settings-actions" hidden={tab === "privacy"} className="flex min-w-0 flex-wrap items-center justify-end gap-2 border-t bg-card">
        <div className="w-full min-[600px]:mr-auto min-[600px]:w-auto min-[600px]:flex-1 empty:hidden">
          {feedback && <Status id="settings-status" feedback={feedback} />}
        </div>
        <Button type="button" id="settings-close" variant="ghost" disabled={busy} onClick={() => run(() => request("close_settings"))}>关闭</Button>
        <Button type="button" id="settings-apply" variant="outline" disabled={busy || !draft} onClick={() => run(() => save())}>应用</Button>
        <Button type="button" id="settings-save-close" disabled={busy || !draft} onClick={() => run(() => save(true))}>保存并关闭</Button>
      </footer>
    </div>
  )
}

import type { SearchEngine } from "@/lib/search-engines"

export const START_PAGE = "https://traychrome.invalid/"
export const BLANK_PAGE = "traychrome:blank"

export const toolbarOptions = [
  ["bookmarks", "收藏夹"], ["history", "历史记录"], ["pin", "置顶"],
  ["zoom", "网页缩放"], ["opacity", "窗口透明度"], ["browser", "外部浏览器"],
  ["ua", "手机／桌面模式"], ["theme", "深色模式"], ["proxy", "代理"], ["settings", "设置"],
] as const

export type IconSetting = { name: string; path: string; crop: string | null }

export type SettingsDraft = {
  window: { width: string; height: string; pinned: boolean; clean: boolean; animation: boolean }
  appearance: {
    dark: boolean; addressAtTop: boolean; toolbar: string[]; defaults: string[]
    rounded: boolean; radius: string; pageRounded: boolean; opacity: number; icon: IconSetting
  }
  hotkeys: {
    enabled: boolean; boss: string; lock: string; pause: boolean; actualBoss: string
    actualLock: string; bossOverride: boolean; lockOverride: boolean
  }
  browser: {
    mobile: boolean; zoom: string; currentZoom: string; currentSite: string | null
    home: string; searchEngine: SearchEngine; enabled: boolean; address: string; pending: boolean
  }
  ads: { enabled: boolean; rules: string; allow: string }
}

export type SettingsResponse = Omit<SettingsDraft, "window" | "appearance"> & {
  window: Omit<SettingsDraft["window"], "width" | "height"> & { width: number; height: number }
  appearance: Omit<SettingsDraft["appearance"], "radius" | "icon"> & { radius: number; icon: string; customIcon: string }
}

export type SettingPage = keyof SettingsDraft
export type EditorState = { saved: SettingsDraft; draft: SettingsDraft }
export type EditField = <K extends SettingPage, P extends keyof SettingsDraft[K]>(
  page: K, field: P, value: SettingsDraft[K][P],
) => void

const editable = {
  window: ["width", "height", "pinned", "clean", "animation"],
  appearance: ["dark", "addressAtTop", "toolbar", "rounded", "radius", "pageRounded", "opacity", "icon"],
  hotkeys: ["enabled", "boss", "lock", "pause"],
  browser: ["mobile", "zoom", "currentZoom", "home", "searchEngine", "enabled", "address"],
  ads: ["enabled", "rules", "allow"],
} as const satisfies { [K in SettingPage]: readonly (keyof SettingsDraft[K])[] }

function same(left: unknown, right: unknown) {
  return JSON.stringify(left) === JSON.stringify(right)
}

export function settingsFrom(response: SettingsResponse): EditorState {
  const { icon, radius, customIcon, ...appearance } = response.appearance
  const saved: SettingsDraft = {
    ...response,
    window: { ...response.window, width: String(response.window.width), height: String(response.window.height) },
    appearance: { ...appearance, radius: String(radius), icon: { name: icon, path: customIcon, crop: null } },
  }
  return { saved, draft: saved }
}

export function mergeSettings<K extends SettingPage>(state: EditorState, page: K, values: Partial<SettingsDraft[K]>): EditorState {
  const saved = { ...state.saved[page], ...values }
  const draft = { ...state.draft[page] }
  for (const key of Object.keys(values) as (keyof SettingsDraft[K])[]) {
    if (same(draft[key], state.saved[page][key])) draft[key] = saved[key]
  }
  return { saved: { ...state.saved, [page]: saved }, draft: { ...state.draft, [page]: draft } }
}

export function changesFor(state: EditorState) {
  const changes: Record<string, Record<string, unknown>> = {}
  function collect<K extends SettingPage>(page: K, fields: readonly (keyof SettingsDraft[K])[]) {
    const values: Record<string, unknown> = {}
    for (const field of fields) {
      const current = state.draft[page][field]
      if (!same(current, state.saved[page][field])) values[String(field)] = current
    }
    if (Object.keys(values).length) changes[page] = values
  }
  collect("window", editable.window)
  collect("appearance", editable.appearance)
  collect("hotkeys", editable.hotkeys)
  collect("browser", editable.browser)
  collect("ads", editable.ads)

  if (changes.browser && "currentZoom" in changes.browser) changes.browser.currentSite = state.saved.browser.currentSite
  if (changes.appearance && "radius" in changes.appearance) {
    changes.appearance.radius = state.draft.appearance.radius.trim() ? Number(state.draft.appearance.radius) : null
  }
  if (changes.appearance && "icon" in changes.appearance) {
    const { name, path, crop } = state.draft.appearance.icon
    Object.assign(changes.appearance, { icon: name, customIcon: path, croppedIcon: crop })
  }
  return changes
}

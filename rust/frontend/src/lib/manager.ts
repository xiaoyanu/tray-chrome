import { invoke } from "@tauri-apps/api/core"
import { useEffect, useEffectEvent } from "react"

export type Panel = "bookmarks" | "history" | "scripts" | "groups"
export type SettingsTab = "window" | "hotkeys" | "about" | "scripts" | "browser" | "appearance" | "ads" | "privacy"

export type PrivacySettings = { enabled: boolean; minutes: number; erase: boolean }

export type ManagerEvent =
  | { event: "privacy_changed"; settings: PrivacySettings }
  | { event: "theme_changed"; dark: boolean }
  | { event: "corners_changed"; rounded: boolean; radius: number }
  | { event: "settings_tab"; tab: SettingsTab; icon: boolean }
  | { event: "icon_settings" | "bookmarks_changed" | "groups_activated" }
  | { event: "ad_toggled"; enabled: boolean }
  | { event: "proxy_toggled"; enabled: boolean; pending: boolean }
  | { event: "opacity_changed"; value: number }
  | { event: "hotkey_capture_ended"; token: number }
  | { event: "hotkeys_changed"; settings: Record<string, unknown> }
  | { event: "script_install"; url: string }
  | { event: "bookmark_edit"; id: string }

type Reply = { id: number; data?: unknown; error?: string; field?: string | null }
type Context = { panel: Panel; dark: boolean; tab: SettingsTab; title: string; radius: number; gutter: number; titleHeight: number }

declare global {
  interface Window {
    trayChromeManager?: Context
    receiveManager: (data: ManagerEvent | Reply) => void
    request: typeof request
  }
}

export class ManagerError extends Error {
  readonly field?: string | null

  constructor(text: string, field?: string | null) {
    super(text)
    this.field = field
  }
}

const pending = new Map<number, { resolve: (value: unknown) => void; reject: (error: Error) => void }>()
const events = new EventTarget()
let serial = 0

export function request<T = unknown>(op: string, args: Record<string, unknown> = {}): Promise<T> {
  const id = ++serial
  return new Promise<T>((resolve, reject) => {
    pending.set(id, { resolve: value => resolve(value as T), reject })
    invoke("manager_request", { request: { id, op, args } }).catch(error => {
      pending.delete(id)
      reject(new Error(String(error)))
    })
  })
}

window.request = request
window.receiveManager = data => {
  if ("event" in data) {
    if (data.event === "theme_changed") setTheme(data.dark)
    if (data.event === "corners_changed") setRadius(data.rounded ? data.radius : 0)
    events.dispatchEvent(new CustomEvent("manager", { detail: data }))
    return
  }
  const call = pending.get(data.id)
  if (!call) return
  pending.delete(data.id)
  if (data.error) call.reject(new ManagerError(data.error, data.field))
  else call.resolve(data.data)
}

export function useManagerEvent(callback: (event: ManagerEvent) => void) {
  const onEvent = useEffectEvent(callback)
  useEffect(() => {
    const handler = (event: Event) => onEvent((event as CustomEvent<ManagerEvent>).detail)
    events.addEventListener("manager", handler)
    return () => events.removeEventListener("manager", handler)
  }, [])
}

export function setTheme(dark: boolean) {
  document.documentElement.classList.toggle("dark", dark)
}

export function setRadius(radius: number) {
  document.documentElement.style.setProperty("--window-radius", radius + "px")
}

export function message(error: unknown) {
  return error instanceof Error ? error.message : String(error)
}

export function chooseFile(accept: string): Promise<File | undefined> {
  return new Promise(resolve => {
    const input = document.createElement("input")
    input.type = "file"
    input.accept = accept
    input.onchange = () => resolve(input.files?.[0])
    input.oncancel = () => resolve(undefined)
    input.click()
  })
}

export function download(name: string, value: string, type: string) {
  const url = URL.createObjectURL(new Blob([value], { type }))
  const link = document.createElement("a")
  link.href = url
  link.download = name
  link.click()
  setTimeout(() => URL.revokeObjectURL(url), 1000)
}

import { invoke } from "@tauri-apps/api/core"
import type { CSSProperties } from "react"
import type { BookmarkEntry } from "./bookmarks"
import type { SearchEngine } from "./search-engines"

export type Rectangle = [number, number, number, number]
export type Tab = { id: number; title: string; url: string }

export interface BrowserState {
  privacyLocked: false
  tabs: Tab[]
  active: number | null
  url: string
  back: boolean
  forward: boolean
  loading: boolean
  top: boolean
  dark: boolean
  clean: boolean
  pinned: boolean
  mobile: boolean
  proxyPending: boolean
  find: boolean
  findTerm: string
  findCount: string
  opacity: number
  zoom: string
  quick: string[]
  bookmarks: BookmarkEntry[] | null
  moreOpen: boolean
  moreMeasured: boolean
  moreClosing: number | null
  sheetRegion: Rectangle | null
  animation: boolean
  sheetKind: "more" | "bookmarks" | "zoom" | "opacity"
  sheet: Rectangle | null
  statusArea: Rectangle | null
  status: string
  startArea: Rectangle | null
  searchEngine: SearchEngine
  pageRadius: number
  layout: { edge: number; nav: number; tabs: number; find: number; padding: number; radius: number }
}

export interface PrivacyState {
  privacyLocked: true
  privacyEpoch: number
  privacyRemaining: number | null
  privacyFeedback: [number, string] | null
  animation: boolean
  dark: boolean
  layout: { padding: number; radius: number }
}

export type ChromeState = BrowserState | PrivacyState

export function unlockPrivacy(pin: string) {
  return invoke("chrome", { request: { type: "privacy_unlock", pin } })
}

declare global {
  interface Window {
    renderChrome: (state: ChromeState) => void
    focusChrome: (id: string) => void
  }
}

export function send(type: string, args: Record<string, unknown> = {}) {
  void invoke("chrome", { request: { type, ...args } }).catch(error => {
    console.error("TrayChrome", error)
  })
}

export function action(name: string) {
  send("action", { name })
}

export function place([left, top, width, height]: Rectangle): CSSProperties {
  return { left, top, width, height }
}

export function anchor(element: Element, top: boolean): [number, number] {
  const box = element.getBoundingClientRect()
  return [Math.round(box.left), Math.round(top ? box.bottom : box.top)]
}

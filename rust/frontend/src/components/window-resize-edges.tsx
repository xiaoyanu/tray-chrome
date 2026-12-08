import { getCurrentWindow } from "@tauri-apps/api/window"

const resizeEdges = [
  ["North", "inset-x-3.5 top-0 h-1.5 cursor-ns-resize"],
  ["South", "inset-x-3.5 bottom-0 h-1.5 cursor-ns-resize"],
  ["West", "inset-y-3.5 left-0 w-1.5 cursor-ew-resize"],
  ["East", "inset-y-3.5 right-0 w-1.5 cursor-ew-resize"],
  ["NorthWest", "top-0 left-0 size-3.5 cursor-nwse-resize"],
  ["NorthEast", "top-0 right-0 size-3.5 cursor-nesw-resize"],
  ["SouthWest", "bottom-0 left-0 size-3.5 cursor-nesw-resize"],
  ["SouthEast", "bottom-0 right-0 size-3.5 cursor-nwse-resize"],
] as const

export function WindowResizeEdges() {
  return resizeEdges.map(([direction, placement]) => (
    <div key={direction} data-resize={direction} aria-hidden="true" className={`absolute z-20 ${placement}`}
      onPointerDown={event => {
        if (event.button !== 0) return
        event.preventDefault()
        void getCurrentWindow().startResizeDragging(direction).catch(error => console.error("TrayChrome", error))
      }} />
  ))
}

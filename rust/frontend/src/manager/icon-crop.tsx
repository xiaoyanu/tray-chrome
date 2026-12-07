import { type PointerEvent, type RefObject, useLayoutEffect, useRef, useState } from "react"
import { Slider } from "@/components/ui/slider"

type Point = { x: number; y: number }
type Crop = Point & { size: number }

export function IconCrop({ image, preview }: { image: HTMLImageElement; preview: RefObject<HTMLCanvasElement | null> }) {
  const width = image.naturalWidth
  const height = image.naturalHeight
  const limit = Math.min(width, height)
  const [crop, setCrop] = useState<Crop>({ x: (width - limit) / 2, y: (height - limit) / 2, size: limit })
  const offset = useRef<Point | null>(null)

  useLayoutEffect(() => {
    const context = preview.current?.getContext("2d")
    if (!context) return
    context.clearRect(0, 0, 256, 256)
    context.drawImage(image, crop.x, crop.y, crop.size, crop.size, 0, 0, 256, 256)
  }, [crop, image, preview])

  function clamp(x: number, y: number, size: number): Crop {
    return { x: Math.max(0, Math.min(width - size, x)), y: Math.max(0, Math.min(height - size, y)), size }
  }

  function point(event: PointerEvent<HTMLDivElement>): Point {
    const rect = event.currentTarget.getBoundingClientRect()
    return { x: (event.clientX - rect.left) * width / rect.width, y: (event.clientY - rect.top) * height / rect.height }
  }

  return (
    <>
      <div role="group" aria-label="拖动或按方向键选择图标区域" tabIndex={0}
        className="relative mx-auto max-h-72 max-w-full touch-none cursor-move overflow-hidden rounded-md bg-muted"
        style={{ width: Math.min(width, 288 * width / height, 360), aspectRatio: width / height }}
        onPointerDown={event => {
          if (event.button !== 0) return
          const { x, y } = point(event)
          const inside = x >= crop.x && y >= crop.y && x <= crop.x + crop.size && y <= crop.y + crop.size
          const next = inside ? crop : clamp(x - crop.size / 2, y - crop.size / 2, crop.size)
          offset.current = { x: x - next.x, y: y - next.y }
          setCrop(next)
          event.currentTarget.setPointerCapture(event.pointerId)
        }} onPointerMove={event => {
          if (!offset.current || !event.currentTarget.hasPointerCapture(event.pointerId)) return
          const { x, y } = point(event)
          setCrop(clamp(x - offset.current.x, y - offset.current.y, crop.size))
        }} onLostPointerCapture={() => { offset.current = null }}
        onKeyDown={event => {
          const step = Math.max(1, limit / (event.shiftKey ? 20 : 100))
          const delta = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] }[event.key]
          if (!delta) return
          event.preventDefault()
          setCrop(clamp(crop.x + delta[0], crop.y + delta[1], crop.size))
        }}>
        <img src={image.src} alt="" draggable={false} className="block h-full w-full select-none" />
        <div className="pointer-events-none absolute border border-white shadow-[0_0_0_600px_#0008]" style={{
          left: crop.x / width * 100 + "%", top: crop.y / height * 100 + "%",
          width: crop.size / width * 100 + "%", height: crop.size / height * 100 + "%",
        }} />
      </div>
      <div className="flex items-center gap-3">
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <span className="shrink-0 text-xs text-muted-foreground">裁剪大小</span>
          <Slider min={5} max={100} thumbLabel="裁剪大小" value={[Math.max(5, Math.round(crop.size * 100 / limit))]}
            className="h-7" onValueChange={([value]) => {
              const next = Math.max(1, Math.floor(limit * value / 100))
              const delta = (crop.size - next) / 2
              setCrop(clamp(crop.x + delta, crop.y + delta, next))
            }} />
        </div>
        <canvas aria-label="图标预览" width={256} height={256} ref={preview} className="size-12 rounded-lg border bg-muted" />
      </div>
    </>
  )
}

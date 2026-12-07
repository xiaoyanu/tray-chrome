import { send } from "@/lib/chrome"

let frame = 0
let animation: Animation | undefined

export function animateVisibility(id: number, from: number, to: number) {
  cancelAnimationFrame(frame)
  animation?.cancel()
  const report = (level: number) => send("visibility_frame", { id, level })
  if (matchMedia("(prefers-reduced-motion: reduce)").matches) {
    report(to)
    return
  }

  const duration = Math.max(65, (to ? 155 : 125) * Math.abs(to - from) / 255)
  // Sample browser timing once per frame so the host can fade both WebView2 surfaces together.
  const effect = new KeyframeEffect(null, [], {
    duration,
    easing: to ? "ease" : "ease-in-out",
    fill: "both",
  })
  const fade = new Animation(effect, document.timeline)
  animation = fade
  fade.play()

  let previous = from
  function sample() {
    const progress = effect.getComputedTiming().progress ?? 0
    if (progress >= 1) {
      report(to)
      fade.cancel()
      animation = undefined
      return
    }
    const level = Math.round(from + (to - from) * progress)
    if (level !== previous && level !== to) {
      report(level)
      previous = level
    }
    frame = requestAnimationFrame(sample)
  }
  frame = requestAnimationFrame(sample)
}

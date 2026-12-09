export type MenuRect = { bounds: [left: number, top: number, right: number, bottom: number]; interactive: boolean }

export function observeMenuLayout(report: (rects: MenuRect[]) => void) {
  let active = true
  let queued = false
  let previous = ""
  const observed = new Set<HTMLElement>()
  const resize = new ResizeObserver(schedule)
  const mutations = new MutationObserver(schedule)

  function measure() {
    const rects: MenuRect[] = []
    for (const menu of observed) {
      if (!menu.isConnected) {
        resize.unobserve(menu)
        observed.delete(menu)
      }
    }
    for (const menu of document.querySelectorAll<HTMLElement>(".tray-menu")) {
      if (!observed.has(menu)) {
        resize.observe(menu)
        observed.add(menu)
      }
      const { left, top, right, bottom, width, height } = menu.getBoundingClientRect()
      // Radix measures off-screen before positioning, and hides detached submenus.
      if (!width || !height || right <= 0 || bottom <= 0 ||
          left >= window.innerWidth || top >= window.innerHeight ||
          getComputedStyle(menu).visibility !== "visible") continue
      rects.push({ bounds: [left, top, right, bottom], interactive: menu.dataset.state === "open" })
    }
    const layout = JSON.stringify([rects, document.documentElement.style.getPropertyValue("--tray-menu-radius")])
    if (rects.length && layout !== previous) {
      previous = layout
      report(rects)
    }
  }

  function schedule() {
    if (queued) return
    queued = true
    // The first report must reach the host before it shows the WebView.
    queueMicrotask(() => {
      queued = false
      if (active) measure()
    })
  }

  mutations.observe(document.body, {
    childList: true,
    subtree: true,
    attributes: true,
    attributeFilter: ["style", "data-state"],
  })
  window.addEventListener("resize", schedule)
  schedule()
  return () => {
    active = false
    mutations.disconnect()
    resize.disconnect()
    window.removeEventListener("resize", schedule)
  }
}

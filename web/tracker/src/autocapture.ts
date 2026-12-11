import type { Track } from "./types"

export function initAutocapture(track: Track): void {
  let lastPath: string | undefined

  function pageview(): void {
    // Defer initial tracking for prerendered or background pages until visible.
    const prerendering = (document as Document & { prerendering?: boolean }).prerendering
    if (document.visibilityState === "hidden" || prerendering) return
    const path = location.pathname
    if (path === lastPath) return
    lastPath = path
    void track("pageview")
  }

  for (const method of ["pushState", "replaceState"] as const) {
    const original = history[method]
    history[method] = function (...args: Parameters<History[typeof method]>) {
      const result = original.apply(this, args)
      // Capture this URL before another route change or a synchronous track() call.
      pageview()
      return result
    }
  }

  window.addEventListener("popstate", () => pageview())
  window.addEventListener("pageshow", (event) => {
    if (event.persisted) {
      // A restored tab can still be hidden. Count it once it becomes visible.
      lastPath = undefined
      pageview()
    }
  })
  document.addEventListener("visibilitychange", () => pageview())
  document.addEventListener("prerenderingchange", () => pageview())
  pageview()
}

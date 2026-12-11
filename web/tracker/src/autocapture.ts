import type { Track } from "./types"

export function initAutocapture(track: Track): void {
  let lastPath: string | undefined

  function pageview(force = false): void {
    // Defer initial tracking for prerendered or background pages until visible.
    const prerendering = (document as Document & { prerendering?: boolean }).prerendering
    if (document.visibilityState === "hidden" || prerendering) return
    const path = location.pathname
    if (!force && path === lastPath) return
    lastPath = path
    void track("pageview")
  }

  for (const method of ["pushState", "replaceState"] as const) {
    const original = history[method]
    history[method] = function (...args: Parameters<History[typeof method]>) {
      const result = original.apply(this, args)
      queueMicrotask(() => pageview())
      return result
    }
  }

  window.addEventListener("popstate", () => pageview())
  window.addEventListener("pageshow", (event) => {
    if (event.persisted) pageview(true)
  })
  document.addEventListener("visibilitychange", () => pageview())
  document.addEventListener("prerenderingchange", () => pageview())
  pageview()
}

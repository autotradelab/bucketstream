import type { TrackerConfig } from "./types"

export function readVisitor(config: TrackerConfig): string | undefined {
  if (!config.visitors) return undefined

  try {
    const key = `bucketstream:visitor:${config.domain}`
    const id = localStorage.getItem(key) || crypto.randomUUID()
    localStorage.setItem(key, id)
    return id
  } catch {
    // Storage can be disabled by the browser. Collection still works without it.
    return undefined
  }
}

import type { TrackerConfig } from "./types"

const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i

export function readVisitor(config: TrackerConfig): string | undefined {
  if (!config.visitors) return undefined

  try {
    const key = `bucketstream:visitor:${config.domain}`
    const stored = localStorage.getItem(key)
    if (stored && uuid.test(stored)) return stored
    const id = crypto.randomUUID()
    localStorage.setItem(key, id)
    return id
  } catch {
    // Storage can be disabled by the browser. Collection still works without it.
    return undefined
  }
}

import type { EventPayload } from "./types"

const maxPending = 64
const requestTimeoutMs = 5_000
const maxQueueMs = 10_000

type Pending = {
  payload: EventPayload
  expires: number
  resolve: (response: Response | undefined) => void
}

export function createSender(endpoint: URL) {
  const queue: Pending[] = []
  let active = 0
  let unloading = false

  // The collector assigns sequence numbers on receipt. Wait for each acknowledgement
  // unless the document is leaving and the next callback may never run.
  function drain() {
    while (!active || unloading) {
      const next = queue.shift()
      if (!next) return
      if (Date.now() >= next.expires) {
        next.resolve(undefined)
        continue
      }
      active++
      const finish = (response: Response | undefined) => {
        active--
        next.resolve(response)
        drain()
      }
      void sendEvent(endpoint, next.payload).then(finish, () => finish(undefined))
    }
  }

  window.addEventListener("pagehide", () => {
    unloading = true
    drain()
  })
  window.addEventListener("pageshow", () => {
    unloading = false
  })

  return (payload: EventPayload) =>
    new Promise<Response | undefined>((resolve) => {
      if (active + queue.length >= maxPending) return resolve(undefined)
      queue.push({ payload, resolve, expires: Date.now() + maxQueueMs })
      drain()
    })
}

async function sendEvent(endpoint: URL, payload: EventPayload): Promise<Response | undefined> {
  let timer: ReturnType<typeof setTimeout> | undefined
  try {
    const controller = new AbortController()
    // Some host applications wrap fetch and may not propagate the abort signal.
    const timeout = new Promise<undefined>((resolve) => {
      timer = setTimeout(() => {
        resolve(undefined)
        controller.abort()
      }, requestTimeoutMs)
    })
    const request = fetch(endpoint, {
      signal: controller.signal,
      method: "POST",
      headers: { "Content-Type": "text/plain" },
      body: JSON.stringify(payload),
      keepalive: true,
      // Omit the page URL from the HTTP Referer, even for same-origin collectors.
      referrer: "",
      // The collector does not need cookies, including on same-origin installs.
      credentials: "omit",
    })
    return await Promise.race([request, timeout])
  } catch {
    // Analytics failures must not become unhandled rejections on the host page.
    return undefined
  } finally {
    clearTimeout(timer)
  }
}

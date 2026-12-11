import type { EventPayload } from "./types"

const maxPending = 64
// Leave time for the collector's 8s S3 write deadline plus transport and admission.
const requestTimeoutMs = 15_000
const maxRetryDelayMs = 5_000
const maxQueueMs = 45_000

function retryDelay(response: Response | undefined) {
  if (response && response.status !== 503) return undefined
  const header = response?.headers?.get("Retry-After")
  // The collector defaults to one second. A cross-origin gateway can hide the header.
  if (!header) return 1_000
  const delay = /^\d+$/.test(header) ? Number(header) * 1_000 : Date.parse(header) - Date.now()
  if (!Number.isFinite(delay) || delay > maxRetryDelayMs) return undefined
  return Math.max(0, delay)
}

type Pending = {
  payload: EventPayload
  expires: number
  resolve: (response: Response | undefined) => void
}

export function createSender(endpoint: URL) {
  const queue: Pending[] = []
  let active = 0
  let unloading = false
  let departures = 0

  async function deliver({ payload, expires }: Pending) {
    const page = departures
    const canRetry = !unloading && !!payload.event_id
    const response = await sendEvent(endpoint, payload)
    if (!canRetry || page !== departures) return response
    const delay = retryDelay(response)
    if (delay === undefined || Date.now() + delay >= expires) return response
    await new Promise<void>((resolve) => setTimeout(resolve, delay))
    // A frozen tab can resume after the collector's deduplication window.
    if (page !== departures || Date.now() >= expires) return response
    return sendEvent(endpoint, payload)
  }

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
      // Host fetch wrappers can throw even when reading response headers.
      const finish = (response: Response | undefined) => {
        active--
        next.resolve(response)
        drain()
      }
      void deliver(next).then(finish, () => finish(undefined))
    }
  }

  window.addEventListener("pagehide", () => {
    departures++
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

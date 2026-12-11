import type { EventPayload } from "./types"

export async function sendEvent(
  endpoint: URL,
  payload: EventPayload,
): Promise<Response | undefined> {
  try {
    return await fetch(endpoint, {
      method: "POST",
      headers: { "Content-Type": "text/plain" },
      body: JSON.stringify(payload),
      keepalive: true,
      // Omit the page URL from the HTTP Referer, even for same-origin collectors.
      referrer: "",
      // The collector does not need cookies, including on same-origin installs.
      credentials: "omit",
    })
  } catch {
    // Analytics failures must not become unhandled rejections on the host page.
    return undefined
  }
}

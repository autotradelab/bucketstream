import { initAutocapture } from "./autocapture"
import { readConfig } from "./config"
import { createTrack } from "./track"

function init(): void {
  const script = document.currentScript
  if (!(script instanceof HTMLScriptElement) || !window.crypto?.randomUUID) return
  if (window.bucketstream?.initialized) return

  const config = readConfig(script)
  if (!config) return

  const track = createTrack(config)
  window.bucketstream = { track, initialized: true }
  initAutocapture(track)
}

init()

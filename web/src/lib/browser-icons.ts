import chrome from "@browser-logos/chrome/chrome_24x24.png"
import chromium from "@browser-logos/chromium/chromium_24x24.png"
import edge from "@browser-logos/edge/edge_24x24.png"
import firefox from "@browser-logos/firefox/firefox_24x24.png"
import opera from "@browser-logos/opera/opera_24x24.png"
import safari from "@browser-logos/safari/safari_24x24.png"
import samsungInternet from "@browser-logos/samsung-internet/samsung-internet_24x24.png"
import uc from "@browser-logos/uc/uc_24x24.png"
import vivaldi from "@browser-logos/vivaldi/vivaldi_24x24.png"
import yandex from "@browser-logos/yandex/yandex_24x24.png"

// Match report labels, not raw user-agent strings. Preserve displayed names and counts.
const BROWSER_ICONS = new Map<string, string>([
  ["chrome", chrome],
  ["chrome mobile", chrome],
  ["chrome mobile ios", chrome],
  ["chrome webview", chrome],
  ["chrome mobile webview", chrome],
  ["headless chrome", chrome],
  ["safari", safari],
  ["mobile safari", safari],
  ["mobile safari ui wkwebview", safari],
  ["firefox", firefox],
  ["firefox mobile", firefox],
  ["firefox mobile ios", firefox],
  ["firefox ios", firefox],
  ["firefox focus", firefox],
  ["firefox reality", firefox],
  ["firefox rocket", firefox],
  ["microsoft edge", edge],
  ["edge", edge],
  ["edge mobile", edge],
  ["edge webview", edge],
  ["headless edge", edge],
  ["vivaldi", vivaldi],
  ["opera", opera],
  ["opera mobile", opera],
  ["opera mini", opera],
  ["opera mini ios", opera],
  ["opera gx", opera],
  ["opera neon", opera],
  ["opera next", opera],
  ["opera devices", opera],
  ["samsung browser", samsungInternet],
  ["samsung internet", samsungInternet],
  ["chromium", chromium],
  ["uc browser", uc],
  ["uc browser mini", uc],
  ["uc browser turbo", uc],
  ["yandex", yandex],
  ["yandex browser", yandex],
  ["yandex browser lite", yandex],
  ["yandex browser corp", yandex],
  ["google chrome", chrome],
  ["chrome ios", chrome],
  ["crios", chrome],
  ["headlesschrome", chrome],
  ["chrome web view", chrome],
  ["safari mobile", safari],
  ["safari ios", safari],
  ["fxios", firefox],
  ["mozilla firefox", firefox],
  ["microsoft edge mobile", edge],
  ["edge ios", edge],
  ["edg", edge],
  ["edga", edge],
  ["edgios", edge],
  ["opr", opera],
  ["opera touch", opera],
  ["samsungbrowser", samsungInternet],
  ["samsung internet browser", samsungInternet],
  ["ucbrowser", uc],
  ["yabrowser", yandex],
])

export function browserIcon(label: string): string | undefined {
  const name = label
    .trim()
    .toLowerCase()
    // Remove dotted versions wherever they occur: "Chrome 130.0 Mobile" and "Edg/130.0".
    .replace(/(?:^|[\s/_.-])(?:version\s+)?v?\d+(?:[._]\d+)*(?=\s|$)/g, " ")
    .replace(/[._/-]+/g, " ")
    .replace(/\s+/g, " ")
    .trim()
  return BROWSER_ICONS.get(name)
}

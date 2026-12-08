import android from "@egoistdeveloper/operating-system-logos/src/24x24/AND.png"
import freeBsd from "@egoistdeveloper/operating-system-logos/src/24x24/BSD.png"
import chromeOs from "@egoistdeveloper/operating-system-logos/src/24x24/COS.png"
import fedora from "@egoistdeveloper/operating-system-logos/src/24x24/FED.png"
import fireOs from "@egoistdeveloper/operating-system-logos/src/24x24/FIR.png"
import harmonyOs from "@egoistdeveloper/operating-system-logos/src/24x24/HAR.png"
import ios from "@egoistdeveloper/operating-system-logos/src/24x24/IOS.png"
import ipadOs from "@egoistdeveloper/operating-system-logos/src/24x24/IPA.png"
import kaiOs from "@egoistdeveloper/operating-system-logos/src/24x24/KOS.png"
import gnuLinux from "@egoistdeveloper/operating-system-logos/src/24x24/LIN.png"
import mac from "@egoistdeveloper/operating-system-logos/src/24x24/MAC.png"
import playstation from "@egoistdeveloper/operating-system-logos/src/24x24/PS3.png"
import tizen from "@egoistdeveloper/operating-system-logos/src/24x24/TIZ.png"
import ubuntu from "@egoistdeveloper/operating-system-logos/src/24x24/UBT.png"
import windows from "@egoistdeveloper/operating-system-logos/src/24x24/WIN.png"

// Same OS families as Plausible's stats/devices/icons.tsx, using our bundled logos.
// Normalize report labels only; the chart retains the original name and counts.
const OS_ICONS = new Map<string, string>([
  ["android", android],
  ["windows", windows],
  ["windows nt", windows],
  ["windows phone", windows],
  ["windows phone os", windows],
  ["mac", mac],
  ["macos", mac],
  ["mac os", mac],
  ["mac os x", mac],
  ["os x", mac],
  ["ios", ios],
  ["iphone os", ios],
  ["ipad os", ipadOs],
  ["ipados", ipadOs],
  ["linux", gnuLinux],
  ["gnu linux", gnuLinux],
  ["ubuntu", ubuntu],
  ["chrome os", chromeOs],
  ["chromeos", chromeOs],
  ["cros", chromeOs],
  ["fire os", fireOs],
  ["fireos", fireOs],
  ["harmony os", harmonyOs],
  ["harmonyos", harmonyOs],
  ["tizen", tizen],
  ["playstation", playstation],
  ["kai os", kaiOs],
  ["kaios", kaiOs],
  ["fedora", fedora],
  ["freebsd", freeBsd],
  ["free bsd", freeBsd],
])

export function operatingSystemIcon(label: string): string | undefined {
  const name = label
    .trim()
    .toLowerCase()
    .replace(/[._/-]+/g, " ")
    .replace(/\s+/g, " ")
    .replace(/\s+v?\d.*$/, "")
  return OS_ICONS.get(name)
}

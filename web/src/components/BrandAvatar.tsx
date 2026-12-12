import { Avatar } from "@astryxdesign/core/Avatar"
import { Icon } from "@astryxdesign/core/Icon"
import { Text } from "@astryxdesign/core/Text"
import { useQuery } from "@tanstack/react-query"
import {
  Bot,
  CircleHelp,
  Globe,
  HardDrive,
  Link,
  type LucideIcon,
  Mail,
  Megaphone,
  Monitor,
  MousePointer2,
  Search,
  ShoppingBag,
  Smartphone,
  Tablet,
  Tv,
  Users,
  Video,
} from "lucide-react"
import { useState } from "react"
import globe from "../assets/globe.svg"
import google from "../assets/google.svg"
import { readFaviconUrl } from "../lib/api"
import { browserIcon } from "../lib/browser-icons"
import { operatingSystemIcon } from "../lib/operating-system-icons"
import { faviconUrl } from "../lib/source-icons"

const DEVICE_ICONS: Record<string, LucideIcon> = {
  desktop: Monitor,
  mobile: Smartphone,
  tablet: Tablet,
}

// Keep in sync with channel labels in telemetry/attribution.rs, referrers.rs and ga4_sources.rs.
const CHANNEL_ICONS: Record<string, LucideIcon> = {
  direct: MousePointer2,
  "organic search": Search,
  "organic social": Users,
  "organic shopping": ShoppingBag,
  "organic video": Video,
  referral: Link,
  email: Mail,
  "paid search": Search,
  "paid social": Users,
  "paid media": Megaphone,
  display: Tv,
  "other campaigns": Megaphone,
  "ai assistants": Bot,
}

function categoryIcon(label: string, kind: "device" | "channel") {
  const icons = kind === "device" ? DEVICE_ICONS : CHANNEL_ICONS
  return icons[label] ?? CircleHelp
}

function TechnologyIcon({ label, kind }: { label: string; kind: "browser" | "operating-system" }) {
  const src = kind === "browser" ? browserIcon(label) : operatingSystemIcon(label)
  const [failedSrc, setFailedSrc] = useState<string>()

  return src && src !== failedSrc ? (
    <img
      src={src}
      alt=""
      aria-hidden
      className="size-5 shrink-0 object-contain"
      onError={() => setFailedSrc(src)}
    />
  ) : (
    <Icon icon={kind === "browser" ? Globe : HardDrive} size="md" color="secondary" aria-hidden />
  )
}

export function BrandAvatar({
  label,
  kind,
  iconHost,
}: {
  label: string
  kind: "browser" | "operating-system" | "origin" | "device" | "channel" | "country"
  iconHost?: string
}) {
  const { data: faviconTemplate } = useQuery({
    queryKey: ["bucketstream", "favicon-config"],
    queryFn: ({ signal }) => readFaviconUrl(signal),
    staleTime: Infinity,
    enabled: kind === "origin" && !!iconHost && iconHost !== "google.com",
  })
  if (kind === "country") {
    const code = label.toUpperCase()
    return /^[A-Z]{2}$/.test(code) && code !== "ZZ" ? (
      <Text size="lg" aria-hidden>
        {String.fromCodePoint(...[...code].map((letter) => 127397 + letter.charCodeAt(0)))}
      </Text>
    ) : (
      <Icon icon={Globe} size="md" color="secondary" aria-hidden />
    )
  }
  if (kind === "browser" || kind === "operating-system") {
    return <TechnologyIcon label={label} kind={kind} />
  }

  const normalized = label.trim().toLowerCase()
  if (kind === "device" || kind === "channel" || (kind === "origin" && normalized === "direct")) {
    return (
      <Icon
        icon={categoryIcon(normalized, kind === "device" ? "device" : "channel")}
        size="md"
        color="secondary"
        aria-hidden
      />
    )
  }
  const src = iconHost === "google.com" ? google : faviconUrl(iconHost, faviconTemplate)

  if (kind === "origin" && !src) {
    return <Icon icon={Globe} size="md" color="secondary" aria-hidden />
  }

  return (
    <Avatar
      src={src}
      fallbackSrc={kind === "origin" ? globe : undefined}
      name={label}
      alt={`${label} icon`}
      size="xsm"
      shape="square"
      tooltip={false}
    />
  )
}

import { HStack } from "@astryxdesign/core/Layout"
import { Link } from "@astryxdesign/core/Link"
import type { ReactNode } from "react"
import autotradelabWordmark from "../assets/autotradelab-wordmark.svg"

export function AppFooter({ children }: { children: ReactNode }) {
  return (
    <HStack
      as="footer"
      hAlign="between"
      vAlign="center"
      wrap="wrap"
      gap={3}
      className="mt-2 border-t border-border pt-4"
    >
      <a
        href="https://autotradelab.com/?utm_source=bucketstream"
        className="inline-flex min-h-9 items-center rounded-sm hover:opacity-80 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
      >
        <img src={autotradelabWordmark} alt="autotradelab" width={148} height={24} />
      </a>
      <HStack vAlign="center" wrap="wrap" gap={4}>
        <Link href="https://db-ip.com/" type="supporting" hasUnderline>
          IP Geolocation by DB-IP
        </Link>
        {children}
      </HStack>
    </HStack>
  )
}

import { HStack, VStack } from "@astryxdesign/core/Layout"
import type { ReactNode } from "react"

export function WebsiteHeader({
  identity,
  activity,
  date,
  actions,
}: {
  identity: ReactNode
  activity: ReactNode
  date: ReactNode
  actions: ReactNode
}) {
  return (
    <VStack as="header" gap={3} className="dashboard-header website-header">
      <HStack hAlign="between" vAlign="center" gap={2} wrap="wrap">
        {identity}
        {actions}
      </HStack>
      <HStack
        className="border-t border-border pt-3"
        hAlign="between"
        vAlign="center"
        gap={2}
        wrap="wrap"
      >
        {activity}
        {date}
      </HStack>
    </VStack>
  )
}

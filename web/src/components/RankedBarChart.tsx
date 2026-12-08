import { HStack, VStack } from "@astryxdesign/core/Layout"
import { Text } from "@astryxdesign/core/Text"
import { Tooltip } from "@astryxdesign/core/Tooltip"
import type { ReactNode } from "react"
import { formatAxisNumber, number } from "../lib/range"

/** A ranked bar list: readable labels over quiet bars, values in a shared column. */
export function RankedBarChart({
  rows,
  label,
  nameLabel = "Name",
  renderLabel,
  compact = false,
  color = "var(--color-icon-blue)",
}: {
  rows: Array<{ name: string; value: number; annotation?: string }>
  label: string
  nameLabel?: string
  compact?: boolean
  color?: string
  renderLabel?: (name: string) => ReactNode
}) {
  const maximum = Math.max(0, ...rows.map((row) => row.value))
  return (
    <VStack gap={2}>
      <HStack hAlign="between" gap={3} paddingInline={2}>
        <Text type="supporting">{nameLabel}</Text>
        <Text type="supporting">{label}</Text>
      </HStack>
      <VStack
        as="ul"
        gap={1}
        className="list-none m-0 p-0"
        aria-label={`${nameLabel} by ${label.toLowerCase()}`}
      >
        {rows.map((row) => (
          <HStack as="li" key={row.name} gap={3} vAlign="center" className="min-w-0">
            <VStack className="relative min-w-0 flex-1" paddingInline={2}>
              <svg
                aria-hidden="true"
                viewBox="0 0 100 100"
                preserveAspectRatio="none"
                className="absolute inset-0 w-full h-full rounded overflow-hidden pointer-events-none"
              >
                <rect
                  width={maximum ? (row.value / maximum) * 100 : 0}
                  height="100"
                  fill={color}
                  fillOpacity={0.09}
                />
              </svg>
              <HStack
                vAlign="center"
                className={compact ? "relative min-w-0 h-7" : "relative min-w-0 h-9"}
              >
                {renderLabel ? renderLabel(row.name) : <Text maxLines={1}>{row.name}</Text>}
              </HStack>
            </VStack>
            <Tooltip
              content={`${number.format(row.value)} ${label.toLowerCase()}${row.annotation ? ` · ${row.annotation}` : ""}`}
              hasHoverIndication={false}
            >
              <HStack
                gap={2}
                hAlign="end"
                className="shrink-0 min-w-14"
                tabIndex={0}
                aria-label={`${number.format(row.value)} ${label.toLowerCase()}${row.annotation ? `, ${row.annotation}` : ""}`}
              >
                <Text hasTabularNumbers>{formatAxisNumber(row.value)}</Text>
                {row.annotation ? (
                  <Text type="supporting" hasTabularNumbers>
                    {row.annotation}
                  </Text>
                ) : null}
              </HStack>
            </Tooltip>
          </HStack>
        ))}
      </VStack>
    </VStack>
  )
}

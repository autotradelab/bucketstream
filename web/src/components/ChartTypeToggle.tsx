import { SegmentedControl, SegmentedControlItem } from "@astryxdesign/core/SegmentedControl"
import { ChartColumn, ChartLine } from "lucide-react"
import type { TrafficChartVariant } from "../lib/reporting"

export function ChartTypeToggle({
  variant,
  onChange,
}: {
  variant: TrafficChartVariant
  onChange: (variant: TrafficChartVariant) => void
}) {
  return (
    <SegmentedControl
      label="Chart type"
      style={{ backgroundColor: "transparent" }}
      size="sm"
      value={variant}
      onChange={(value) => {
        if (value === "area" || value === "bar") onChange(value)
      }}
    >
      <SegmentedControlItem
        value="area"
        label="Line chart"
        isLabelHidden
        icon={<ChartLine size={16} aria-hidden="true" />}
      />
      <SegmentedControlItem
        value="bar"
        label="Bar chart"
        isLabelHidden
        icon={<ChartColumn size={16} aria-hidden="true" />}
      />
    </SegmentedControl>
  )
}

import { createSerializer, parseAsString, parseAsStringLiteral } from "nuqs"
import { presets } from "./range"

export const settingsSections = [
  { value: "installation", label: "Installation" },
  { value: "events", label: "Custom events" },
  { value: "funnels", label: "Funnels" },
] as const
export type SettingsSection = (typeof settingsSections)[number]["value"]

const dashboardViews = ["detailed", "compact"] as const
export type DashboardView = (typeof dashboardViews)[number]

export const dashboardSearch = {
  site: parseAsString,
  settings: parseAsStringLiteral(settingsSections.map(({ value }) => value)),
  host: parseAsString,
  view: parseAsStringLiteral(dashboardViews),
  range: parseAsStringLiteral(presets.map(({ label }) => label))
    .withDefault(presets[1].label)
    .withOptions({ clearOnDefault: false }),
}

export const dashboardHref = createSerializer(dashboardSearch)

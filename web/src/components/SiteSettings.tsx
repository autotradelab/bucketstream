import { Button } from "@astryxdesign/core/Button"
import { Heading } from "@astryxdesign/core/Heading"
import { HStack, VStack } from "@astryxdesign/core/Layout"
import { Link } from "@astryxdesign/core/Link"
import { Text } from "@astryxdesign/core/Text"
import { useMutation, useQuery } from "@tanstack/react-query"
import { useState } from "react"
import { Link as RouterLink } from "react-router"
import { type BreakdownRow, errorMessage, type Range, type Site, setEventGoal } from "../lib/api"
import { dashboardHref, type SettingsSection, settingsSections } from "../lib/dashboard-search"
import { number } from "../lib/range"
import { settingsQueryOptions } from "../lib/report-queries"
import { AnalyticsPanel } from "./AnalyticsPanel"
import { FunnelSettings } from "./Funnels"
import { TrackingInstructions } from "./TrackingSetup"

type Counts = { events?: BreakdownRow[]; loaded: boolean; error: unknown }
function countLabel(total: number, { loaded, error }: Counts) {
  if (error) return "Count unavailable"
  if (!loaded) return "Loading…"
  return `${number.format(total)} ${total === 1 ? "event" : "events"}`
}

export function GoalCounts({ goals, ...counts }: Counts & { goals: string[] }) {
  const totals = new Map(counts.events?.map((row) => [row.label, row.count]))
  return (
    <AnalyticsPanel>
      <VStack gap={3}>
        <Heading level={2}>Event goals</Heading>
        {goals.map((name) => (
          <HStack key={name} hAlign="between" gap={3}>
            <Text>{name}</Text>
            <Text>{countLabel(totals.get(name) ?? 0, counts)}</Text>
          </HStack>
        ))}
      </VStack>
    </AnalyticsPanel>
  )
}

export function SiteSettings({
  site,
  section,
  search,
  admin,
  range,
  rangeLabel,
  onSaved,
}: {
  site: Site
  section: SettingsSection
  search: string
  admin: boolean
  range: Range
  rangeLabel: string
  onSaved: () => Promise<void>
}) {
  const [name, setName] = useState("")
  const [copyStatus, setCopyStatus] = useState("")
  const goals = site.goals ?? []
  const events = useQuery(settingsQueryOptions(site, range, "events", section === "events"))
  const counts = {
    events: events.data,
    loaded: events.isSuccess,
    error: events.error,
  }
  const totals = new Map(counts.events?.map((row) => [row.label, row.count]))
  const edit = useMutation({
    mutationFn: ({ name, enabled }: { name: string; enabled: boolean }) =>
      setEventGoal(site.id, name, enabled),
    onSuccess: async (_, change) => {
      if (change.enabled) setName("")
      await onSaved()
    },
  })
  const invalid =
    !name.trim() ||
    name === "pageview" ||
    new TextEncoder().encode(name).length > 100 ||
    Array.from(name).some(
      (c) => c.charCodeAt(0) < 32 || (c.charCodeAt(0) >= 127 && c.charCodeAt(0) <= 159),
    )
  async function copy(snippet: string, event: string) {
    try {
      await navigator.clipboard.writeText(snippet)
      setCopyStatus(`Copied the call for ${event}.`)
    } catch {
      setCopyStatus("Select the tracking call and copy it manually.")
    }
  }
  return (
    <VStack gap={4}>
      <Link
        as={RouterLink}
        href={dashboardHref(`/${search}`, { settings: null })}
        type="supporting"
      >
        ← Back to stats
      </Link>
      <Heading level={1}>Settings for {site.host}</Heading>
      <section className="grid items-start gap-6 border-t border-border pt-5 md:grid-cols-[12rem_minmax(0,1fr)]">
        <VStack as="nav" aria-label="Site settings" gap={2}>
          {settingsSections.map(({ value: key, label }) => (
            <Link
              key={key}
              as={RouterLink}
              href={dashboardHref(`/${search}`, { settings: key })}
              aria-current={key === section ? "page" : undefined}
              className={`rounded-md px-3 py-2 ${key === section ? "bg-muted font-semibold" : ""}`}
            >
              {label}
            </Link>
          ))}
        </VStack>
        <AnalyticsPanel>
          <VStack gap={4}>
            {section === "installation" ? (
              <>
                <Heading level={2}>Install the tracking script</Heading>
                <TrackingInstructions site={site} />
              </>
            ) : section === "funnels" ? (
              <FunnelSettings site={site} admin={admin} range={range} onSaved={onSaved} />
            ) : (
              <>
                <Heading level={2}>Custom events</Heading>
                <Text color="secondary">
                  Save an event as a goal to follow its count on the site report. Names are
                  case-sensitive.
                </Text>
                {admin ? (
                  <form
                    onSubmit={(e) => {
                      e.preventDefault()
                      if (!invalid && !goals.includes(name) && !edit.isPending)
                        edit.mutate({ name, enabled: true })
                    }}
                  >
                    <VStack gap={2}>
                      <label htmlFor="goal-name">Event name</label>
                      <input
                        id="goal-name"
                        className="rounded-md border border-border px-3 py-2"
                        value={name}
                        onChange={(event) => setName(event.target.value)}
                        placeholder="signup"
                        list="observed-events"
                      />
                      <datalist id="observed-events">
                        {counts.events?.map((row) => (
                          <option key={row.label} value={row.label} />
                        ))}
                      </datalist>
                      {name && (invalid || goals.includes(name)) ? (
                        <Text role="status">
                          {invalid
                            ? "Use a custom name of up to 100 bytes without control characters. The name pageview is reserved."
                            : "This event is already a goal."}
                        </Text>
                      ) : null}
                      <HStack>
                        <Button
                          type="submit"
                          label="Add goal"
                          isDisabled={invalid || goals.includes(name) || edit.isPending}
                        />
                      </HStack>
                    </VStack>
                  </form>
                ) : (
                  <Text type="supporting">Enable site administration to manage goals.</Text>
                )}
                {edit.error && <Text role="alert">{errorMessage(edit.error)}</Text>}
                <Heading level={3}>Saved goals</Heading>
                {goals.length ? (
                  <Text type="supporting">
                    Counts cover all domains for the last{" "}
                    {rangeLabel === "24h" ? "24 hours" : rangeLabel.replace("d", " days")}. Call the
                    snippet after the tracker loads when the action occurs.
                  </Text>
                ) : (
                  <Text color="secondary">No event goals saved for this site.</Text>
                )}
                {counts.error ? <Text role="alert">{errorMessage(counts.error)}</Text> : null}
                {goals.map((goal) => {
                  const snippet = `window.bucketstream.track(${JSON.stringify(goal).replaceAll("<", "\\u003c")})`
                  return (
                    <VStack key={goal} gap={2} className="min-w-0 border-t border-border pt-3">
                      <HStack gap={3} hAlign="between" wrap="wrap">
                        <Text weight="medium">{goal}</Text>
                        <Text>{countLabel(totals.get(goal) ?? 0, counts)}</Text>
                      </HStack>
                      <pre className="rounded-md bg-muted p-3 whitespace-pre-wrap wrap-anywhere">
                        <code>{snippet}</code>
                      </pre>
                      <HStack gap={2}>
                        <Button
                          size="sm"
                          label="Copy call"
                          onClick={() => void copy(snippet, goal)}
                        />
                        {admin && (
                          <Button
                            size="sm"
                            variant="ghost"
                            label="Remove goal"
                            isDisabled={edit.isPending}
                            onClick={() => edit.mutate({ name: goal, enabled: false })}
                          />
                        )}
                      </HStack>
                    </VStack>
                  )
                })}
                {copyStatus && <Text role="status">{copyStatus}</Text>}
              </>
            )}
          </VStack>
        </AnalyticsPanel>
      </section>
    </VStack>
  )
}

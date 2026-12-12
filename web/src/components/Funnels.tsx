import { Button } from "@astryxdesign/core/Button"
import { Heading } from "@astryxdesign/core/Heading"
import { HStack, VStack } from "@astryxdesign/core/Layout"
import { Selector } from "@astryxdesign/core/Selector"
import { Text } from "@astryxdesign/core/Text"
import { TextInput } from "@astryxdesign/core/TextInput"
import { useMutation, useQuery } from "@tanstack/react-query"
import { useRef, useState } from "react"
import {
  type Breakdowns,
  errorMessage,
  type Funnel,
  type FunnelStep,
  type Range,
  type Site,
  setFunnel,
} from "../lib/api"
import { number } from "../lib/range"
import { settingsQueryOptions } from "../lib/report-queries"
import { AnalyticsPanel } from "./AnalyticsPanel"

const emptyStep = (): FunnelStep => ({ kind: "page", value: "" })
const percent = new Intl.NumberFormat("en", { style: "percent", maximumFractionDigits: 1 })
const label = (step: FunnelStep) => `${step.kind === "page" ? "Page" : "Event"} · ${step.value}`

export function FunnelSettings({
  site,
  admin,
  range,
  onSaved,
}: {
  site: Site
  admin: boolean
  range: Range
  onSaved: () => Promise<void>
}) {
  const [editing, setEditing] = useState<Funnel | "new" | null>(null)
  const suggest = admin && editing !== null
  const pages = useQuery(settingsQueryOptions(site, range, "pages", suggest))
  const events = useQuery(settingsQueryOptions(site, range, "events", suggest))
  const [name, setName] = useState("")
  const nextId = useRef(0)
  const draftStep = (step: FunnelStep) => ({ ...step, id: ++nextId.current })
  const [steps, setSteps] = useState<(FunnelStep & { id: number })[]>([])
  const definitions = site.funnels ?? []
  const save = useMutation({
    mutationFn: (change: {
      name: string
      steps: FunnelStep[] | null
      previous: FunnelStep[] | null
    }) => setFunnel(site.id, change.name, change.steps, change.previous),
    onSuccess: async () => {
      await onSaved()
      setEditing(null)
    },
  })
  function open(funnel: Funnel | "new") {
    save.reset()
    setEditing(funnel)
    setName(funnel === "new" ? "" : funnel.name)
    setSteps((funnel === "new" ? [emptyStep(), emptyStep()] : funnel.steps).map(draftStep))
  }
  function changeStep(index: number, step: FunnelStep) {
    setSteps(steps.map((s, i) => (i === index ? { ...step, id: s.id } : s)))
  }
  function move(index: number, offset: number) {
    const next = [...steps]
    next.splice(index + offset, 0, ...next.splice(index, 1))
    setSteps(next)
  }
  const duplicate = editing === "new" && definitions.some((f) => f.name === name.trim())
  return (
    <VStack gap={4}>
      <Heading level={2}>Funnels</Heading>
      <Text color="secondary">
        Measure how many sessions reach each step in order. Other activity can happen between steps.
      </Text>
      {definitions.map((f) => (
        <HStack
          key={f.name}
          hAlign="between"
          wrap="wrap"
          gap={3}
          className="border-t border-border pt-3"
        >
          <VStack gap={1}>
            <Text weight="medium">{f.name}</Text>
            <Text type="supporting">{f.steps.map(label).join(" → ")}</Text>
          </VStack>
          {admin && !editing && (
            <HStack gap={2}>
              <Button size="sm" label="Edit" onClick={() => open(f)} isDisabled={save.isPending} />
              <Button
                size="sm"
                variant="ghost"
                label="Remove funnel"
                isDisabled={save.isPending}
                onClick={() => save.mutate({ name: f.name, steps: null, previous: f.steps })}
              />
            </HStack>
          )}
        </HStack>
      ))}
      {!definitions.length && !editing && <Text>No funnels configured for this site.</Text>}
      {admin && !editing && (
        <HStack>
          <Button label="Add funnel" onClick={() => open("new")} isDisabled={save.isPending} />
        </HStack>
      )}
      {admin && editing && (
        <form
          onSubmit={(e) => {
            e.preventDefault()
            if (!duplicate && !save.isPending && name.trim() && steps.every((s) => s.value.trim()))
              save.mutate({
                name: editing === "new" ? name.trim() : editing.name,
                steps: steps.map(({ kind, value }) => ({ kind, value })),
                previous: editing === "new" ? null : editing.steps,
              })
          }}
        >
          <fieldset disabled={save.isPending}>
            <VStack gap={3}>
              <TextInput
                label="Funnel name"
                value={name}
                onChange={setName}
                isReadOnly={editing !== "new"}
                placeholder="Trial signup"
              />
              {duplicate && <Text role="alert">A funnel already uses this name.</Text>}
              {steps.map((step, i) => (
                <fieldset key={step.id} className="border-t border-border py-2">
                  <legend>Step {i + 1}</legend>
                  <VStack gap={2}>
                    <Selector
                      label={`Step ${i + 1} type`}
                      value={step.kind}
                      options={[
                        { value: "page", label: "Page" },
                        { value: "event", label: "Custom event" },
                      ]}
                      onChange={(kind) =>
                        changeStep(i, { kind: kind === "page" ? "page" : "event", value: "" })
                      }
                    />
                    <label htmlFor={`funnel-step-${i}`}>
                      {step.kind === "page" ? "Exact page path" : "Event name"}
                    </label>
                    <input
                      id={`funnel-step-${i}`}
                      className="rounded-md border border-border px-3 py-2"
                      required
                      list={`funnel-${step.kind}s`}
                      value={step.value}
                      placeholder={step.kind === "page" ? "/pricing" : "signup"}
                      onChange={(e) => changeStep(i, { ...step, value: e.target.value })}
                    />
                    <HStack gap={2} wrap="wrap">
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        label="Move up"
                        isDisabled={i === 0}
                        onClick={() => move(i, -1)}
                      />
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        label="Move down"
                        isDisabled={i === steps.length - 1}
                        onClick={() => move(i, 1)}
                      />
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        label="Remove step"
                        isDisabled={steps.length <= 2}
                        onClick={() => setSteps(steps.filter((_, idx) => idx !== i))}
                      />
                    </HStack>
                  </VStack>
                </fieldset>
              ))}
              <datalist id="funnel-pages">
                {pages.data?.map((p) => (
                  <option key={p.label} value={p.label} />
                ))}
              </datalist>
              <datalist id="funnel-events">
                {Array.from(
                  new Set([...(site.goals ?? []), ...(events.data ?? []).map((e) => e.label)]),
                ).map((value) => (
                  <option key={value} value={value} />
                ))}
              </datalist>
              <HStack gap={2} wrap="wrap">
                <Button
                  type="button"
                  label="Add step"
                  isDisabled={steps.length >= 8}
                  onClick={() => setSteps([...steps, draftStep(emptyStep())])}
                />
                <Button
                  type="submit"
                  variant="primary"
                  label="Save funnel"
                  isDisabled={
                    duplicate ||
                    !name.trim() ||
                    steps.some((s) => !s.value.trim()) ||
                    save.isPending
                  }
                />
                <Button
                  type="button"
                  label="Cancel"
                  variant="ghost"
                  onClick={() => {
                    save.reset()
                    setEditing(null)
                  }}
                />
              </HStack>
            </VStack>
          </fieldset>
        </form>
      )}
      {save.error && <Text role="alert">{errorMessage(save.error)}</Text>}
    </VStack>
  )
}

export function FunnelReport({ report, error }: { report?: Breakdowns; error: unknown }) {
  return (
    <AnalyticsPanel>
      <VStack gap={4}>
        <Heading level={2}>Funnels</Heading>
        {error ? (
          <Text role="alert">{errorMessage(error)}</Text>
        ) : !report ? (
          <Text role="status">Loading funnels…</Text>
        ) : report.funnel_limit_reached ? (
          <Text>
            This selection contains too many matching events to calculate funnels. Choose a shorter
            date range or a single domain.
          </Text>
        ) : report.rolled_up ? (
          <Text>
            Session sequences are unavailable for this range.{" "}
            {report.funnel_raw_from
              ? `Choose a range starting on or after ${new Date(report.funnel_raw_from * 1000).toISOString().slice(0, 10)} UTC.`
              : "Choose a range with raw event history."}
          </Text>
        ) : (
          report.funnels?.map((f) => {
            const started = f.reached[0]
            const finished = f.reached[f.reached.length - 1]
            return (
              <VStack key={f.name} gap={2}>
                <Heading level={3}>{f.name}</Heading>
                <Text>
                  {started
                    ? `${number.format(finished)} of ${number.format(started)} sessions completed (${percent.format(finished / started)}).`
                    : "No sessions started this funnel in the selected range."}
                </Text>
                <table className="w-full text-left text-sm">
                  <thead>
                    <tr>
                      <th scope="col">Step</th>
                      <th scope="col">Sessions reached</th>
                      <th scope="col">Lost since previous step</th>
                    </tr>
                  </thead>
                  <tbody>
                    {f.steps.map((s, i) => {
                      const reached = f.reached[i],
                        previous = f.reached[i - 1]
                      return (
                        // biome-ignore lint/suspicious/noArrayIndexKey: The step position identifies this read-only result, including repeated steps.
                        <tr key={i} className="border-t border-border">
                          <th scope="row" className="py-2 font-normal">
                            {i + 1}. {label(s)}
                          </th>
                          <td>{number.format(reached)}</td>
                          <td>
                            {!i
                              ? "—"
                              : previous
                                ? `${number.format(previous - reached)} (${percent.format((previous - reached) / previous)})`
                                : "0 (—)"}
                          </td>
                        </tr>
                      )
                    })}
                  </tbody>
                </table>
              </VStack>
            )
          })
        )}
      </VStack>
    </AnalyticsPanel>
  )
}

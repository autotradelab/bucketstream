import { Button } from "@astryxdesign/core/Button"
import { HStack, VStack } from "@astryxdesign/core/Layout"
import { Text } from "@astryxdesign/core/Text"
import { TextInput } from "@astryxdesign/core/TextInput"
import { useQuery } from "@tanstack/react-query"
import { Check, ChevronDown, ChevronUp, Copy } from "lucide-react"
import { type ReactNode, useId, useRef, useState } from "react"
import { readPublicCollectorUrl, type Site } from "../lib/api"
import { trackingSnippet } from "../lib/tracking-snippet"

export function TrackingInstructions({ site }: { site?: Site }) {
  const { data: publicCollectorUrl } = useQuery({
    queryKey: ["bucketstream", "tracking-setup"],
    queryFn: ({ signal }) => readPublicCollectorUrl(signal),
    staleTime: 5 * 60 * 1000,
    retry: false,
  })
  const [collectorOverride, setCollector] = useState<string>()
  const collector = collectorOverride ?? publicCollectorUrl ?? ""
  const [enteredHost, setHostname] = useState("")
  const hostname = site?.host ?? enteredHost
  const [touched, setTouched] = useState(false)
  const [copiedSnippet, setCopiedSnippet] = useState("")
  const [copyError, setCopyError] = useState("")
  const [showHelp, setShowHelp] = useState(false)
  const helpId = useId()
  const collectorErrorId = useId()
  const codeRef = useRef<HTMLElement>(null)
  const snippet = trackingSnippet(collector, hostname)
  const collectorInvalid = Boolean(collector.trim() && !trackingSnippet(collector, "example.com"))
  const copied = Boolean(snippet && copiedSnippet === snippet)
  async function copyScript() {
    if (!snippet) return
    try {
      await navigator.clipboard.writeText(snippet)
      setCopiedSnippet(snippet)
      setCopyError("")
    } catch {
      const code = codeRef.current
      const selection = window.getSelection()
      if (!code || !selection) {
        setCopyError("Could not copy the script. Select it to copy it manually.")
        return
      }
      const range = document.createRange()
      range.selectNodeContents(code)
      selection.removeAllRanges()
      selection.addRange(range)
      setCopyError("Script selected. Use your keyboard’s copy command.")
    }
  }
  return (
    <VStack gap={4}>
      <VStack gap={4}>
        {!site ? (
          <TextInput
            label="Website domain"
            value={hostname}
            placeholder="example.com"
            description="Register this hostname with Add website first."
            onChange={(value) => {
              setHostname(value.trim())
              setCopyError("")
            }}
          />
        ) : null}
        <TextInput
          label="Collector URL"
          status={touched && collectorInvalid ? { type: "error" } : undefined}
          aria-describedby={touched && collectorInvalid ? collectorErrorId : undefined}
          type="url"
          value={collector}
          placeholder="https://collect.example.com"
          description="Your public Bucketstream endpoint."
          onBlur={() => setTouched(true)}
          onChange={(value) => {
            setCollector(value)
            setCopyError("")
          }}
        />
        {touched && collectorInvalid ? (
          <Text role="alert" id={collectorErrorId}>
            Enter an HTTP or HTTPS address without a path, query, or login details.
          </Text>
        ) : null}
      </VStack>
      {snippet ? (
        <VStack gap={3} className="border-t border-border pt-4">
          <HStack hAlign="between" vAlign="center" gap={3} wrap="wrap">
            <Text weight="medium">Tracking script</Text>
            <Button
              label={copied ? "Copied" : "Copy script"}
              variant="primary"
              size="sm"
              icon={copied ? <Check className="size-4" /> : <Copy className="size-4" />}
              onClick={() => void copyScript()}
            />
          </HStack>
          <pre className="min-w-0 rounded-md border border-border bg-muted p-3 whitespace-pre-wrap wrap-anywhere text-sm leading-relaxed">
            <code ref={codeRef} className="font-mono">
              {highlightTrackingSnippet(snippet)}
            </code>
          </pre>
          <Text type="supporting">Paste before &lt;/head&gt;, then publish your website.</Text>
          {copyError || copied ? (
            <Text role="status" type="supporting">
              {copyError || "Copied to clipboard."}
            </Text>
          ) : null}
        </VStack>
      ) : null}

      <VStack gap={3}>
        <HStack hAlign="start">
          <Button
            label={showHelp ? "Hide setup help" : "Need help with setup?"}
            size="sm"
            variant="ghost"
            icon={showHelp ? <ChevronUp className="size-4" /> : <ChevronDown className="size-4" />}
            aria-expanded={showHelp}
            aria-controls={helpId}
            onClick={() => setShowHelp((value) => !value)}
          />
        </HStack>
        {showHelp ? (
          <VStack gap={3} id={helpId} className="border-t border-border pt-3">
            <Text type="supporting">
              The collector is the public address serving tracker.js. Use the script on each
              registered hostname; for a CMS, paste it into header injection or custom code.
            </Text>
            <Text type="supporting">
              After publishing, visit your website and check the recent pageviews beside your site
              name. This refreshes every 15 seconds. If no visit appears, check that tracker.js
              loads and the collector is reachable.
            </Text>
          </VStack>
        ) : null}
      </VStack>
    </VStack>
  )
}

function highlightTrackingSnippet(snippet: string) {
  const parts: ReactNode[] = []
  let end = 0
  for (const match of snippet.matchAll(/("[^"]*"|<\/?script|>|\b(?:defer|src|data-domain)\b)/g)) {
    const token = match[0]
    const start = match.index
    parts.push(snippet.slice(end, start))
    const color = token.startsWith('"')
      ? "text-[var(--color-icon-teal)]"
      : token.startsWith("<") || token === ">"
        ? "text-[var(--color-icon-blue)]"
        : "text-[var(--color-icon-purple)]"
    parts.push(
      <Text key={start} as="span" className={`font-mono text-sm ${color}`}>
        {token}
      </Text>,
    )
    end = start + token.length
  }
  parts.push(snippet.slice(end))
  return parts
}

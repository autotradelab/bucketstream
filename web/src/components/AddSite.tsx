import { Button } from "@astryxdesign/core/Button"
import { Heading } from "@astryxdesign/core/Heading"
import { HStack, VStack } from "@astryxdesign/core/Layout"
import { Text } from "@astryxdesign/core/Text"
import { TextInput } from "@astryxdesign/core/TextInput"
import { useMutation } from "@tanstack/react-query"
import { ChevronDown, ChevronUp, LockKeyhole, Plus } from "lucide-react"
import { type FormEvent, useId, useState } from "react"
import { createSite, errorMessage, type Site } from "../lib/api"
import { normalizeDomain } from "../lib/website-input"
import { SetupDialog } from "./SetupDialog"

export function AddSite({
  tile = false,
  onCreated,
  canCreate = true,
  checking = false,
  availabilityError,
  onRetry,
}: {
  tile?: boolean
  onCreated: (site: Site) => Promise<void>
  canCreate?: boolean
  checking?: boolean
  availabilityError?: unknown
  onRetry?: () => void
}) {
  const [isOpen, setIsOpen] = useState(false)
  const [primaryDomain, setPrimaryDomain] = useState("")
  const [showAdmin, setShowAdmin] = useState(false)
  const formId = useId()
  const adminId = useId()
  const mutation = useMutation({
    mutationFn: createSite,
    onSuccess: async (site) => {
      await onCreated(site)
      close()
    },
  })
  const available = canCreate && !checking
  const hasInput = Boolean(primaryDomain.trim())
  function close() {
    setIsOpen(false)
    setPrimaryDomain("")
    setShowAdmin(false)
    mutation.reset()
  }
  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (!available || !hasInput || mutation.isPending) return
    mutation.mutate(normalizeDomain(primaryDomain))
  }
  return (
    <>
      {tile ? (
        <button
          type="button"
          className="min-h-36 cursor-pointer flex flex-col gap-2 items-center justify-center border border-border bg-background hover:bg-muted/50 focus-visible:outline-ring"
          onClick={() => setIsOpen(true)}
        >
          <Plus aria-hidden="true" size={20} /> Add another website
        </button>
      ) : (
        <Button label="Add website" size="sm" variant="ghost" onClick={() => setIsOpen(true)} />
      )}
      <SetupDialog
        open={isOpen}
        onOpenChange={(open) => {
          if (!open && !mutation.isPending) close()
        }}
        title="Add a website"
        description="Give your traffic a place to land."
        footer={
          <>
            <Button
              label={available ? "Cancel" : "Close"}
              variant="ghost"
              isDisabled={mutation.isPending}
              onClick={close}
            />
            {available ? (
              <Button
                label="Create website"
                type="submit"
                form={formId}
                variant="primary"
                isDisabled={!hasInput}
                isLoading={mutation.isPending}
              />
            ) : onRetry ? (
              <Button label="Check availability" isLoading={checking} onClick={onRetry} />
            ) : null}
          </>
        }
      >
        {available ? (
          <form id={formId} onSubmit={submit}>
            <VStack gap={6}>
              <TextInput
                label="Hostname"
                description="The domain you want to track, such as example.com or app.example.com."
                value={primaryDomain}
                onChange={setPrimaryDomain}
                isRequired
                hasAutoFocus
                autoComplete="off"
                placeholder="example.com"
                isDisabled={mutation.isPending}
              />
              <Text type="supporting">
                Each hostname has its own dashboard. The www alias shares the same website.
              </Text>
              {mutation.isError ? <Text role="alert">{errorMessage(mutation.error)}</Text> : null}
            </VStack>
          </form>
        ) : checking ? (
          <VStack gap={3} role="status" aria-live="polite">
            <Heading level={3}>Checking site administration</Heading>
            <Text color="secondary">Connecting to your dashboard…</Text>
          </VStack>
        ) : availabilityError ? (
          <VStack gap={3}>
            <Heading level={3}>Couldn’t check access</Heading>
            <Text role="alert">{errorMessage(availabilityError)}</Text>
          </VStack>
        ) : (
          <VStack gap={5}>
            <HStack gap={3} vAlign="center">
              <LockKeyhole aria-hidden="true" className="size-5 text-muted-foreground" />
              <Heading level={3}>Site creation is turned off</Heading>
            </HStack>
            <Text color="secondary">
              Your administrator can enable it, or register your website directly in the site
              manifest.
            </Text>
            <Button
              label="Administrator instructions"
              variant="ghost"
              icon={
                showAdmin ? <ChevronUp className="size-4" /> : <ChevronDown className="size-4" />
              }
              aria-expanded={showAdmin}
              aria-controls={adminId}
              onClick={() => setShowAdmin((value) => !value)}
            />
            {showAdmin ? (
              <VStack id={adminId} gap={3} className="border-t border-border pt-4">
                <Text>
                  Enable this setting on the protected dashboard, allow write access to the site
                  manifest, and restart Bucketstream.
                </Text>
                <Text type="code">BUCKETSTREAM_SITE_ADMIN=true</Text>
                <Text type="supporting">
                  Alternatively, add the site ID and hostname directly to the configured site
                  manifest, then restart Bucketstream.
                </Text>
              </VStack>
            ) : null}
          </VStack>
        )}
      </SetupDialog>
    </>
  )
}

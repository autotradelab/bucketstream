import { Heading } from "@astryxdesign/core/Heading"
import { VStack } from "@astryxdesign/core/Layout"
import { Text } from "@astryxdesign/core/Text"
import type { Site } from "../lib/api"
import { AddSite } from "./AddSite"
import { AnalyticsPanel } from "./AnalyticsPanel"

export function SiteOnboarding({
  canAdd,
  onCreated,
}: {
  canAdd: boolean
  onCreated: (site: Site) => Promise<void>
}) {
  return (
    <AnalyticsPanel>
      <VStack gap={6}>
        <VStack gap={2}>
          <Heading level={2} type="display-3">
            Your first website starts here.
          </Heading>
          <Text color="secondary">
            No websites yet. Add your website, install the tracker, and see your first visit.
          </Text>
        </VStack>
        <VStack gap={3}>
          <Heading level={3}>1. Add your website</Heading>
          <Text>Enter the hostname you want to track, such as example.com or app.example.com.</Text>
          {canAdd ? (
            <AddSite onCreated={onCreated} />
          ) : (
            <Text>
              Ask your Bucketstream administrator to register your website in the site manifest, or
              enable site administration so you can use Add website here. Changes made directly to
              the manifest require a Bucketstream restart.
            </Text>
          )}
        </VStack>
        <VStack gap={2}>
          <Heading level={3}>2. Install the tracking script</Heading>
          <Text>
            After adding your website, enter your public collector URL and copy the generated script
            into your website’s HTML head. You can reopen these instructions from Settings on the
            website report.
          </Text>
        </VStack>
        <VStack gap={2}>
          <Heading level={3}>3. See your first visit</Heading>
          <Text>
            Publish your changes, visit your website, then open its report. Recent pageviews appear
            beside your website name and refresh every 15 seconds.
          </Text>
        </VStack>
      </VStack>
    </AnalyticsPanel>
  )
}

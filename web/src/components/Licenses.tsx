import { AppShell } from "@astryxdesign/core/AppShell"
import { Collapsible } from "@astryxdesign/core/Collapsible"
import { Heading } from "@astryxdesign/core/Heading"
import { HStack, Layout, LayoutContent, VStack } from "@astryxdesign/core/Layout"
import { Link } from "@astryxdesign/core/Link"
import { Text } from "@astryxdesign/core/Text"
import { Link as RouterLink } from "react-router"
import projectLicense from "../../../LICENSE?raw"
import auditUrl from "../../../LICENSE_AUDIT.md?url"
import inventoryUrl from "../../../licenses/dependency-inventory.csv?url"
import notice from "../../../NOTICE?raw"
import deviceLicense from "../../../vendor/device-detector/LICENSE?raw"
import deviceProvenance from "../../../vendor/device-detector/README.md?raw"
import referrerLicense from "../../../vendor/snowplow-referer-parser/COPYING?raw"
import { AnalyticsPanel } from "./AnalyticsPanel"
import { AppFooter } from "./AppFooter"

const acknowledgements = [
  {
    name: "Astryx Core and Neutral theme",
    terms: "MIT",
    description: "Interface components and theme. Copyright Meta Platforms, Inc.",
    href: "https://github.com/meta/astryx",
    license: "./third-party/astryx/LICENSE",
  },
  {
    name: "Figtree",
    terms: "SIL Open Font License 1.1",
    description: "Copyright 2022 The Figtree Project Authors. Dashboard typeface.",
    href: "https://github.com/erikdkennedy/figtree",
    license: "./third-party/figtree/LICENSE.txt",
  },
  {
    name: "DB-IP Country Lite",
    terms: "CC BY 4.0",
    description:
      "IP Geolocation by DB-IP. The December 2026 Country Lite snapshot is bundled unchanged.",
    href: "https://db-ip.com",
    license: "https://creativecommons.org/licenses/by/4.0/",
  },
  {
    name: "Natural Earth",
    terms: "Public domain",
    description: "Country boundaries from Natural Earth v5.1.2, with reduced coordinate precision.",
    href: "https://www.naturalearthdata.com/",
    license: "https://www.naturalearthdata.com/about/terms-of-use/",
  },
  {
    name: "Browser Logos",
    terms: "MIT for non-trademark material; logos remain their owners’ property",
    description: "Unmodified browser logos identify browsers and do not imply endorsement.",
    href: "https://github.com/alrra/browser-logos",
    license: "./third-party/browser-logos/NOTICE",
  },
  {
    name: "Operating System Logos",
    terms: "MIT; trademarks remain their owners’ property",
    description: "Copyright 2019 Yıldıray Eyüp Erdoğan. Used to identify operating systems.",
    href: "https://github.com/egoistdeveloper/operating-system-logos",
    license: "./third-party/operating-system-logos/LICENSE",
  },
  {
    name: "mapcn",
    terms: "MIT",
    description: "Map interface components.",
    href: "https://github.com/AnmolSaini16/mapcn",
    license: "./third-party/mapcn/LICENSE",
  },
  {
    name: "MapLibre GL JS",
    terms: "BSD-3-Clause and bundled third-party notices",
    description: "Interactive map rendering.",
    href: "https://github.com/maplibre/maplibre-gl-js",
    license: "./third-party/mapcn/MAPLIBRE-LICENSE.txt",
  },
  {
    name: "Lucide",
    terms: "ISC and inherited MIT notices",
    description: "Interface icons.",
    href: "https://lucide.dev/",
    license: "./third-party/mapcn/LUCIDE-LICENSE.txt",
  },
  {
    name: "shadcn/ui",
    terms: "MIT",
    description: "Chart and map integration components.",
    href: "https://ui.shadcn.com/",
    license: "./third-party/shadcn/LICENSE.md",
  },
]

const sections = [
  { id: "project-license", label: "Bucketstream license" },
  { id: "datasets", label: "Bundled datasets" },
  { id: "third-party", label: "Third-party credits" },
  { id: "additional-notices", label: "Dependency information" },
]

export function Licenses() {
  return (
    <AppShell height="auto" variant="surface" contentPadding={0}>
      <Layout
        height="auto"
        className="container mx-auto max-w-6xl print:max-w-full"
        padding={6}
        content={
          <LayoutContent>
            <VStack gap={8}>
              <VStack as="header" gap={3} className="border-b border-border pb-6">
                <Link as={RouterLink} href="/" type="supporting" hasUnderline>
                  Back to dashboard
                </Link>
                <Heading level={1} className="text-2xl tracking-tight sm:text-4xl">
                  Licenses & acknowledgements
                </Heading>
                <Text color="secondary" className="max-w-prose">
                  Bucketstream is built with third-party software, datasets, and artwork. Their
                  licenses and credits are separate from the license for Bucketstream’s own code.
                </Text>
              </VStack>
              <VStack gap={6} className="md:grid md:grid-cols-5 md:items-start md:gap-8">
                <VStack
                  as="nav"
                  aria-label="On this page"
                  gap={3}
                  className="border-b border-border pb-4 md:sticky md:top-6 md:border-b-0 md:pb-0"
                >
                  <Text type="supporting" weight="semibold">
                    On this page
                  </Text>
                  <VStack gap={2} className="grid grid-cols-2 md:flex">
                    {sections.map(({ id, label }) => (
                      <Link key={id} href={`#${id}`} type="supporting" hasUnderline>
                        {label}
                      </Link>
                    ))}
                  </VStack>
                </VStack>
                <VStack gap={8} className="min-w-0 md:col-span-4">
                  <VStack as="section" gap={3} aria-labelledby="project-license">
                    <AnalyticsPanel>
                      <VStack gap={3}>
                        <Heading level={2} className="scroll-mt-6" id="project-license">
                          Bucketstream · Elastic License 2.0
                        </Heading>
                        <Text className="max-w-prose">
                          You may use, modify, and redistribute Bucketstream under ELv2. You may not
                          offer it to third parties as a hosted or managed service that provides
                          access to a substantial set of its features or functionality. License-key
                          functionality and licensing notices are also protected. The full terms
                          below govern use.
                        </Text>
                        <Text type="supporting">Source-available · SPDX: Elastic-2.0</Text>
                        <LicenseText
                          title="Read the full Elastic License 2.0"
                          text={projectLicense}
                        />
                        <LicenseText title="Bucketstream notice" text={notice} />
                      </VStack>
                    </AnalyticsPanel>
                  </VStack>
                  <VStack as="section" gap={4} aria-labelledby="datasets">
                    <Heading level={2} className="scroll-mt-6" id="datasets">
                      Bundled datasets
                    </Heading>
                    <VStack gap={2} className="border-t border-border pt-4">
                      <Heading level={3}>Matomo Device Detector rules · LGPL-3.0-or-later</Heading>
                      <Text className="max-w-prose">
                        Copyright Matomo contributors. Pinned upstream rules are included unchanged.
                      </Text>
                      <LicenseText title="Device Detector license" text={deviceLicense} />
                      <LicenseText
                        title="Device Detector source and revision"
                        text={deviceProvenance}
                      />
                    </VStack>
                    <VStack gap={2} className="border-t border-border pt-4">
                      <Heading level={3}>Snowplow referrer data · GPLv3</Heading>
                      <Text className="max-w-prose">
                        Referrer rules from Snowplow, with upstream credit to Matomo data, copyright
                        2012 Matthieu Aubry. This dataset retains its GPLv3 terms.
                      </Text>
                      <LicenseText title="Referrer data license" text={referrerLicense} />
                    </VStack>
                  </VStack>
                  <VStack as="section" gap={4} aria-labelledby="third-party">
                    <Heading level={2} className="scroll-mt-6" id="third-party">
                      Third-party credits
                    </Heading>
                    {acknowledgements.map((item) => (
                      <VStack
                        key={item.name}
                        as="article"
                        gap={2}
                        className="border-t border-border pt-4 sm:grid sm:grid-cols-3 sm:gap-4"
                      >
                        <VStack gap={1} className="sm:col-span-2">
                          <Heading level={3}>{item.name}</Heading>
                          <Text type="supporting" color="secondary">
                            {item.description}
                          </Text>
                        </VStack>
                        <VStack gap={2}>
                          <Text type="supporting">{item.terms}</Text>
                          <HStack gap={3} wrap="wrap">
                            <Link
                              href={item.href}
                              aria-label={`${item.name} project`}
                              type="supporting"
                              hasUnderline
                            >
                              Project
                            </Link>
                            <Link
                              href={item.license}
                              aria-label={`${item.name} license and notices`}
                              type="supporting"
                              hasUnderline
                            >
                              License & notices
                            </Link>
                          </HStack>
                        </VStack>
                      </VStack>
                    ))}
                  </VStack>
                  <VStack as="section" gap={2} aria-labelledby="additional-notices">
                    <Heading level={2} className="scroll-mt-6" id="additional-notices">
                      Dependency information
                    </Heading>
                    <Text className="max-w-prose">
                      The dashboard notice bundle includes license texts and copyright notices for
                      the dependencies in the release build.
                    </Text>
                    <HStack gap={3} wrap="wrap">
                      <Link
                        href="./third-party/dashboard-dependencies.txt"
                        type="supporting"
                        hasUnderline
                      >
                        Dashboard dependency notices
                      </Link>
                      <Link href={inventoryUrl} type="supporting" hasUnderline>
                        Historical inventory (CSV)
                      </Link>
                      <Link href={auditUrl} type="supporting" hasUnderline>
                        Licensing review
                      </Link>
                    </HStack>
                  </VStack>
                </VStack>
              </VStack>
              <AppFooter>
                <Link as={RouterLink} href="/" type="supporting" hasUnderline>
                  Dashboard
                </Link>
              </AppFooter>
            </VStack>
          </LayoutContent>
        }
      />
    </AppShell>
  )
}

function LicenseText({ title, text }: { title: string; text: string }) {
  return (
    <Collapsible trigger={title} defaultIsOpen={false}>
      <VStack padding={4} className="mt-2 max-w-prose border border-border bg-muted">
        <Text
          as="p"
          type="supporting"
          className="whitespace-pre-wrap wrap-anywhere leading-relaxed"
        >
          {text}
        </Text>
      </VStack>
    </Collapsible>
  )
}

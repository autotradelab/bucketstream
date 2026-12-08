import { Card } from "@astryxdesign/core/Card"
import { VStack } from "@astryxdesign/core/Layout"
import { Plus } from "lucide-react"
import type { ComponentProps } from "react"

function RegistrationMarks() {
  return (
    <>
      {["-top-2 -left-2", "-top-2 -right-2", "-bottom-2 -left-2", "-bottom-2 -right-2"].map(
        (position) => (
          <Plus
            key={position}
            aria-hidden="true"
            strokeWidth={1}
            className={`absolute z-10 size-4 text-muted-foreground pointer-events-none ${position}`}
          />
        ),
      )}
    </>
  )
}

/** Report panels share the concept's frame; status cards keep their semantic treatment. */
export function AnalyticsPanel({
  children,
  variant = "default",
  padding = 4,
  ...props
}: ComponentProps<typeof Card>) {
  if (variant !== "default")
    return (
      <Card variant={variant} padding={padding} {...props}>
        {children}
      </Card>
    )
  return (
    <VStack
      padding={padding}
      gap={0}
      className="relative min-w-0 border border-border bg-background"
      {...props}
    >
      <RegistrationMarks />
      {children}
    </VStack>
  )
}

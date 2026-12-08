import { Dialog, DialogHeader } from "@astryxdesign/core/Dialog"
import { HStack, VStack } from "@astryxdesign/core/Layout"
import { Plus } from "lucide-react"
import type { ReactNode } from "react"

function SetupDivider() {
  return (
    <HStack className="relative border-t border-border mx-6" aria-hidden="true">
      <Plus strokeWidth={1} className="absolute -left-2 -top-2 size-4 text-muted-foreground" />
      <Plus strokeWidth={1} className="absolute -right-2 -top-2 size-4 text-muted-foreground" />
    </HStack>
  )
}

export function SetupDialog({
  open,
  onOpenChange,
  title,
  description,
  children,
  footer,
  wide = false,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  title: string
  description: string
  children: ReactNode
  footer: ReactNode
  wide?: boolean
}) {
  return (
    <Dialog
      isOpen={open}
      onOpenChange={onOpenChange}
      purpose="form"
      width={wide ? 560 : 480}
      padding={0}
      maxHeight="90dvh"
    >
      <VStack gap={0}>
        <VStack padding={5} gap={0}>
          <DialogHeader
            title={title}
            subtitle={description}
            onOpenChange={onOpenChange}
            hasDivider={false}
          />
        </VStack>
        <SetupDivider />
        <VStack padding={5} gap={4}>
          {children}
        </VStack>
        <HStack
          gap={3}
          hAlign="end"
          vAlign="center"
          wrap="wrap"
          padding={4}
          className="sticky bottom-0 border-t border-border bg-background"
        >
          {footer}
        </HStack>
      </VStack>
    </Dialog>
  )
}

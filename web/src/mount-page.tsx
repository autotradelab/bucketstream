import { Theme } from "@astryxdesign/core/theme"
import { type ReactNode, StrictMode } from "react"
import { createRoot } from "react-dom/client"
import "@astryxdesign/core/reset.css"
import "@astryxdesign/core/astryx.css"
import { defaultThemeSlug, themes } from "./astryx-themes"

export function mountPage(page: ReactNode) {
  const root = document.getElementById("root")
  if (!root) throw new Error("Page root element is missing")

  createRoot(root).render(
    <StrictMode>
      <Theme theme={themes[defaultThemeSlug]} mode="light">
        {page}
      </Theme>
    </StrictMode>,
  )
}

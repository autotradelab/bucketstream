import { useQuery } from "@tanstack/react-query"

const defaults = { name: "Bucketstream", logo: "/favicon.svg" }

function logoUrl(value: unknown) {
  if (typeof value !== "string" || !value.trim()) return defaults.logo
  try {
    const url = new URL(value, window.location.origin)
    if (url.protocol === "https:" || url.origin === window.location.origin) {
      return url.href
    }
  } catch {
    // An invalid installation setting falls back to the product mark.
  }
  return defaults.logo
}

export function useBranding() {
  const { data } = useQuery({
    queryKey: ["installation-branding"],
    staleTime: Infinity,
    queryFn: async ({ signal }) => {
      const response = await fetch("/branding.json", { signal, cache: "no-cache" })
      if (!response.ok) return defaults
      const config = await response.json()
      return {
        name:
          typeof config?.name === "string" && config.name.trim()
            ? config.name.trim()
            : defaults.name,
        logo: logoUrl(config?.logo),
      }
    },
  })
  return data ?? defaults
}

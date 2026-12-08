// Selected components vendored from https://www.mapcn.dev/r/map.json.
// Copyright (c) 2025 Anmoldeep Singh. See public/third-party/mapcn/LICENSE.
"use client"

import type * as MapLibreGL from "maplibre-gl"
import type { PopupOptions } from "maplibre-gl"
import workerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?worker&url"
import "maplibre-gl/dist/maplibre-gl.css"

import { type ClassValue, clsx } from "clsx"
import type * as GeoJSON from "geojson"
import { Minus, Plus, X } from "lucide-react"
import {
  createContext,
  forwardRef,
  type ReactNode,
  useContext,
  useEffect,
  useId,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
} from "react"
import { createPortal } from "react-dom"
import { twMerge } from "tailwind-merge"

function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs))
}

type MapLibreModule = typeof MapLibreGL

let maplibrePromise: Promise<MapLibreModule> | null = null

function loadMapLibre() {
  maplibrePromise ??= import("maplibre-gl")
    .then((lib) => {
      // The stock URL is relative to MapLibre's own entry point. Vite relocates that module.
      lib.setWorkerUrl(workerUrl)
      return lib
    })
    .catch((error) => {
      maplibrePromise = null
      throw error
    })
  return maplibrePromise
}

if (typeof window !== "undefined") loadMapLibre().catch(() => {})

const defaultStyles = {
  dark: "https://basemaps.cartocdn.com/gl/dark-matter-gl-style/style.json",
  light: "https://basemaps.cartocdn.com/gl/positron-gl-style/style.json",
}

// A tile-less, dependency-free style with a transparent background. Use it for
// data visualizations (choropleths, world arcs, dot maps) where you draw your
// own layers and don't need a street basemap. The easiest way to opt in is the
// `blank` prop:
//   <Map blank>...</Map>
// The transparent background lets the themed container show through.
const blankMapStyle: MapLibreGL.StyleSpecification = {
  version: 8,
  sources: {},
  layers: [
    {
      id: "background",
      type: "background",
      paint: { "background-color": "rgba(0, 0, 0, 0)" },
    },
  ],
}

// On a globe the background only covers the sphere, so a neutral tint gives it
// a visible edge in both themes.
const blankGlobeStyle: MapLibreGL.StyleSpecification = {
  ...blankMapStyle,
  projection: { type: "globe" },
  layers: [
    {
      id: "background",
      type: "background",
      paint: { "background-color": "rgba(128, 128, 128, 0.12)" },
    },
  ],
}

// Prevent equivalent inline style objects from triggering a full map style reload.
function useStableValue<T>(value: T): T {
  const key = useMemo(() => JSON.stringify(value) ?? "", [value])
  // biome-ignore lint/correctness/useExhaustiveDependencies: Equal serialized styles must not reload the map.
  return useMemo(() => value, [key])
}

function mergeHoverPaint<T extends Record<string, unknown>>(
  paint: T,
  hoverPaint: T | undefined,
): T {
  if (!hoverPaint) return paint
  const merged: Record<string, unknown> = { ...paint }
  for (const [key, hoverValue] of Object.entries(hoverPaint)) {
    if (hoverValue === undefined) continue
    const baseValue = merged[key]
    merged[key] =
      baseValue === undefined
        ? hoverValue
        : ["case", ["boolean", ["feature-state", "hover"], false], hoverValue, baseValue]
  }
  return merged as T
}

type Theme = "light" | "dark"

// Check the document for an explicit theme (works with next-themes, etc.).
// Covers both `attribute="class"` (the default) and `attribute="data-theme"`.
function getDocumentTheme(): Theme | null {
  if (typeof document === "undefined") return null
  const root = document.documentElement
  if (root.classList.contains("dark")) return "dark"
  if (root.classList.contains("light")) return "light"
  const dataTheme = root.dataset.theme
  if (dataTheme === "dark" || dataTheme === "light") return dataTheme
  return null
}

// Get system preference
function getSystemTheme(): Theme {
  if (typeof window === "undefined") return "light"
  return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light"
}

function useResolvedTheme(themeProp?: "light" | "dark"): Theme {
  const [detectedTheme, setDetectedTheme] = useState<Theme>(
    () => getDocumentTheme() ?? getSystemTheme(),
  )

  useEffect(() => {
    if (themeProp) return // Skip detection if theme is provided via prop

    // Watch for document theme changes (e.g., next-themes toggling the class
    // or the data-theme attribute).
    const observer = new MutationObserver(() => {
      const docTheme = getDocumentTheme()
      if (docTheme) {
        setDetectedTheme(docTheme)
      }
    })
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class", "data-theme"],
    })

    // Also watch for system preference changes
    const mediaQuery = window.matchMedia("(prefers-color-scheme: dark)")
    const handleSystemChange = (e: MediaQueryListEvent) => {
      // Only use system preference if no document class is set
      if (!getDocumentTheme()) {
        setDetectedTheme(e.matches ? "dark" : "light")
      }
    }
    mediaQuery.addEventListener("change", handleSystemChange)

    return () => {
      observer.disconnect()
      mediaQuery.removeEventListener("change", handleSystemChange)
    }
  }, [themeProp])

  return themeProp ?? detectedTheme
}

type MapContextValue = {
  map: MapLibreGL.Map | null
  mapLib: MapLibreModule | null
  isLoaded: boolean
  resolvedTheme: Theme
}

const MapContext = createContext<MapContextValue | null>(null)

function useMap() {
  const context = useContext(MapContext)
  if (!context) {
    throw new Error("useMap must be used within a Map component")
  }
  return context
}

function useMapLib() {
  const { mapLib } = useMap()
  if (!mapLib) {
    throw new Error("useMapLib must be used within a Map component")
  }
  return mapLib
}

/** Map viewport state */
type MapViewport = {
  /** Center coordinates [longitude, latitude] */
  center: [number, number]
  /** Zoom level */
  zoom: number
  /** Bearing (rotation) in degrees */
  bearing: number
  /** Pitch (tilt) in degrees */
  pitch: number
}

type MapStyleOption = string | MapLibreGL.StyleSpecification

type MapRef = MapLibreGL.Map

type MapProps = {
  children?: ReactNode
  /** Additional CSS classes for the map container */
  className?: string
  /**
   * Theme for the map. If not provided, automatically detects system preference.
   * Pass your theme value here.
   */
  theme?: Theme
  /** Custom map styles for light and dark themes. Overrides the default Carto styles. */
  styles?: {
    light?: MapStyleOption
    dark?: MapStyleOption
  }
  /**
   * Use a transparent, tile-less basemap instead of the default Carto street
   * basemap — a blank canvas. Used alone it renders nothing; add your own
   * layers on top (`<MapGeoJSON>`, `<MapArc>`, markers, etc.). Ideal for data
   * visualizations (choropleths, arcs, dot maps). Globes get a tinted sphere.
   * Ignored when an explicit `styles` prop is provided.
   */
  blank?: boolean
  /** Map projection type. Use `{ type: "globe" }` for 3D globe view. */
  projection?: MapLibreGL.ProjectionSpecification
  /**
   * Controlled viewport. When provided with onViewportChange,
   * the map becomes controlled and viewport is driven by this prop.
   */
  viewport?: Partial<MapViewport>
  /**
   * Callback fired continuously as the viewport changes (pan, zoom, rotate, pitch).
   * Can be used standalone to observe changes, or with `viewport` prop
   * to enable controlled mode where the map viewport is driven by your state.
   */
  onViewportChange?: (viewport: MapViewport) => void
  /** Show a loading indicator on the map */
  loading?: boolean
} & Omit<MapLibreGL.MapOptions, "container" | "style">

function DefaultLoader() {
  return (
    <div className="bg-background/50 absolute inset-0 z-10 flex items-center justify-center">
      <div className="flex gap-1">
        <span className="bg-muted-foreground/60 size-1.5 animate-pulse rounded-full" />
        <span className="bg-muted-foreground/60 size-1.5 animate-pulse rounded-full [animation-delay:150ms]" />
        <span className="bg-muted-foreground/60 size-1.5 animate-pulse rounded-full [animation-delay:300ms]" />
      </div>
    </div>
  )
}

function getViewport(map: MapLibreGL.Map): MapViewport {
  const center = map.getCenter()
  return {
    center: [center.lng, center.lat],
    zoom: map.getZoom(),
    bearing: map.getBearing(),
    pitch: map.getPitch(),
  }
}

const MapView = forwardRef<MapRef, MapProps>(function MapView(
  {
    children,
    className,
    theme: themeProp,
    styles,
    blank = false,
    projection,
    viewport,
    onViewportChange,
    loading = false,
    ...props
  },
  ref,
) {
  const containerRef = useRef<HTMLDivElement>(null)
  const [mapLib, setMapLib] = useState<MapLibreModule | null>(null)
  const [mapInstance, setMapInstance] = useState<MapLibreGL.Map | null>(null)
  const [isLoaded, setIsLoaded] = useState(false)
  const [isStyleLoaded, setIsStyleLoaded] = useState(false)
  const [pendingStyle, setPendingStyle] = useState<MapStyleOption | null>(null)
  const currentStyleRef = useRef<MapStyleOption | null>(null)
  const styleSwapInFlightRef = useRef(false)
  const internalUpdateRef = useRef(false)
  const resolvedTheme = useResolvedTheme(themeProp)

  const isControlled = viewport !== undefined && onViewportChange !== undefined

  const onViewportChangeRef = useRef(onViewportChange)
  onViewportChangeRef.current = onViewportChange

  const stableStyles = useStableValue(styles)
  const isGlobe = projection?.type === "globe"

  const mapStyles = useMemo(() => {
    // Explicit styles win. Otherwise `blank` opts into the transparent
    // tile-less basemap; with neither, fall back to the Carto defaults.
    if (stableStyles) {
      return {
        dark: stableStyles.dark ?? defaultStyles.dark,
        light: stableStyles.light ?? defaultStyles.light,
      }
    }
    if (blank) {
      const style = isGlobe ? blankGlobeStyle : blankMapStyle
      return { dark: style, light: style }
    }
    return defaultStyles
  }, [stableStyles, blank, isGlobe])

  const initOptionsRef = useRef({ props, viewport, resolvedTheme, mapStyles })
  initOptionsRef.current = { props, viewport, resolvedTheme, mapStyles }

  // Expose the map instance to the parent component
  useImperativeHandle(ref, () => mapInstance as MapLibreGL.Map, [mapInstance])

  // Initialize the map once maplibre-gl has loaded
  useEffect(() => {
    let cancelled = false
    let map: MapLibreGL.Map | undefined

    loadMapLibre()
      .then((lib) => {
        if (cancelled || !containerRef.current) return

        // Latest props, not the first render's
        const { props, viewport, resolvedTheme, mapStyles } = initOptionsRef.current
        const initialStyle = resolvedTheme === "dark" ? mapStyles.dark : mapStyles.light
        currentStyleRef.current = initialStyle

        // Create the map (no painter means WebGL2 is unavailable)
        const instance = new lib.Map({
          container: containerRef.current,
          style: initialStyle,
          renderWorldCopies: false,
          attributionControl: {
            compact: true,
          },
          ...props,
          ...viewport,
        })
        if (!instance.painter) throw new lib.GPUInitializationError({}, null)
        map = instance

        // Track load state
        instance.on("load", () => setIsLoaded(true))
        instance.on("style.load", () => {
          styleSwapInFlightRef.current = false
          setIsStyleLoaded(true)
        })
        // Skip viewport changes triggered by internal updates
        instance.on("move", () => {
          if (internalUpdateRef.current) return
          onViewportChangeRef.current?.(getViewport(instance))
        })

        // set values for context
        setMapLib(lib)
        setMapInstance(instance)
      })
      // Rethrow during render so an error boundary catches it
      .catch((error) => {
        if (cancelled) return
        setMapInstance(() => {
          throw error
        })
      })

    return () => {
      cancelled = true
      if (!map) return
      map.remove()
      setIsLoaded(false)
      setIsStyleLoaded(false)
      setMapInstance(null)
    }
  }, [])

  // Sync controlled viewport to map
  useEffect(() => {
    if (!mapInstance || !isControlled || !viewport) return
    if (mapInstance.isMoving()) return

    const current = getViewport(mapInstance)
    const next = {
      center: viewport.center ?? current.center,
      zoom: viewport.zoom ?? current.zoom,
      bearing: viewport.bearing ?? current.bearing,
      pitch: viewport.pitch ?? current.pitch,
    }

    if (
      next.center[0] === current.center[0] &&
      next.center[1] === current.center[1] &&
      next.zoom === current.zoom &&
      next.bearing === current.bearing &&
      next.pitch === current.pitch
    ) {
      return
    }

    internalUpdateRef.current = true
    mapInstance.jumpTo(next)
    internalUpdateRef.current = false
  }, [mapInstance, isControlled, viewport])

  // Handle style change: close the gate (so layer children tear down and
  // re-add on the incoming style) - the swap itself is staged to the effect below.
  useEffect(() => {
    if (!mapInstance || !resolvedTheme) return

    const newStyle = resolvedTheme === "dark" ? mapStyles.dark : mapStyles.light

    if (currentStyleRef.current === newStyle) return

    currentStyleRef.current = newStyle
    setIsStyleLoaded(false)
    setPendingStyle(newStyle)
  }, [mapInstance, resolvedTheme, mapStyles])

  useEffect(() => {
    if (!mapInstance || !pendingStyle) return

    setPendingStyle(null)
    styleSwapInFlightRef.current = true
    // Full reload (no diff) so `style.load` fires deterministically. A
    // successful diff would never fire it, leaving isStyleLoaded stuck false.
    mapInstance.setStyle(pendingStyle, { diff: false })
  }, [mapInstance, pendingStyle])

  // Sync projection when the prop changes after mount.
  useEffect(() => {
    if (!mapInstance || !isStyleLoaded || !projection) return
    if (styleSwapInFlightRef.current) return
    mapInstance.setProjection(projection)
  }, [mapInstance, isStyleLoaded, projection])

  const contextValue = useMemo(
    () => ({
      map: mapInstance,
      mapLib,
      isLoaded: isLoaded && isStyleLoaded,
      resolvedTheme,
    }),
    [mapInstance, mapLib, isLoaded, isStyleLoaded, resolvedTheme],
  )

  return (
    <MapContext.Provider value={contextValue}>
      <div ref={containerRef} className={cn("relative h-full w-full", className)}>
        {(!isLoaded || loading) && <DefaultLoader />}
        {/* SSR-safe: children render only when map is loaded on client */}
        {mapInstance && children}
      </div>
    </MapContext.Provider>
  )
})

function PopupCloseButton({ onClick }: { onClick: () => void }) {
  return (
    <button
      type="button"
      onClick={onClick}
      aria-label="Close popup"
      className="focus-visible:ring-ring hover:bg-muted text-foreground absolute top-1 right-1 z-10 inline-flex size-5 cursor-pointer items-center justify-center rounded-sm transition-colors focus:outline-none focus-visible:ring-2 focus-visible:ring-inset"
    >
      <X className="size-3.5" />
    </button>
  )
}

function ControlButton({
  onClick,
  label,
  children,
}: {
  onClick: () => void
  label: string
  children: React.ReactNode
}) {
  return (
    <button
      onClick={onClick}
      aria-label={label}
      type="button"
      className={cn(
        "flex size-8 items-center justify-center transition-colors",
        "first:rounded-t-md last:rounded-b-md",
        "hover:bg-accent dark:hover:bg-accent/40",
        "focus-visible:ring-ring focus-visible:ring-2 focus-visible:outline-none focus-visible:ring-inset",
      )}
    >
      {children}
    </button>
  )
}

function MapControls() {
  const { map } = useMap()

  return (
    <div className="absolute top-2 right-2 z-10 flex flex-col gap-1.5">
      <div className="border-border bg-background [&>button:not(:last-child)]:border-border flex flex-col overflow-hidden rounded-md border shadow-sm [&>button:not(:last-child)]:border-b">
        <ControlButton
          onClick={() => map?.zoomTo(map.getZoom() + 1, { duration: 300 })}
          label="Zoom in"
        >
          <Plus className="size-4" />
        </ControlButton>
        <ControlButton
          onClick={() => map?.zoomTo(map.getZoom() - 1, { duration: 300 })}
          label="Zoom out"
        >
          <Minus className="size-4" />
        </ControlButton>
      </div>
    </div>
  )
}

type MapPopupProps = {
  /** Longitude coordinate for popup position */
  longitude: number
  /** Latitude coordinate for popup position */
  latitude: number
  /** Callback when popup is closed */
  onClose?: () => void
  /** Popup content */
  children: ReactNode
  /** Additional CSS classes for the popup container */
  className?: string
  /** Show a close button in the popup (default: false) */
  closeButton?: boolean
} & Omit<PopupOptions, "className" | "closeButton">

function MapPopup({
  longitude,
  latitude,
  onClose,
  children,
  className,
  closeButton = false,
  ...popupOptions
}: MapPopupProps) {
  const { map } = useMap()
  const { Popup } = useMapLib()
  const onCloseRef = useRef(onClose)
  onCloseRef.current = onClose
  const container = useMemo(() => document.createElement("div"), [])
  const { offset, maxWidth } = popupOptions

  const [popup] = useState(() => {
    const popupInstance = new Popup({
      offset: 16,
      ...popupOptions,
      closeButton: false,
    })
      .setMaxWidth("none")
      .setLngLat([longitude, latitude])

    return popupInstance
  })

  useEffect(() => {
    if (!map) return

    const onCloseProp = () => onCloseRef.current?.()

    popup.on("close", onCloseProp)

    popup.setDOMContent(container)
    popup.addTo(map)

    return () => {
      popup.off("close", onCloseProp)
      if (popup.isOpen()) {
        popup.remove()
      }
    }
  }, [map, container, popup])

  // Sync popup position and options when they change.
  useEffect(() => {
    const current = popup.getLngLat()
    if (!current || current.lng !== longitude || current.lat !== latitude) {
      popup.setLngLat([longitude, latitude])
    }
    popup.setOffset(offset ?? 16)
    if (maxWidth) {
      popup.setMaxWidth(maxWidth)
    }
  }, [popup, longitude, latitude, offset, maxWidth])

  const handleClose = () => {
    popup.remove()
  }

  return createPortal(
    <div
      className={cn(
        "bg-popover text-popover-foreground relative max-w-62 rounded-md border p-3 shadow-md",
        "animate-in fade-in-0 zoom-in-95 duration-200 ease-out",
        className,
      )}
    >
      {closeButton && <PopupCloseButton onClick={handleClose} />}
      {children}
    </div>,
    container,
  )
}

type MapGeoJSONData<P extends GeoJSON.GeoJsonProperties = GeoJSON.GeoJsonProperties> =
  | GeoJSON.FeatureCollection<GeoJSON.Geometry, P>
  | GeoJSON.Feature<GeoJSON.Geometry, P>
  | GeoJSON.Geometry
  | string

type MapFillPaint = NonNullable<MapLibreGL.FillLayerSpecification["paint"]>
type MapLinePaint = NonNullable<MapLibreGL.LineLayerSpecification["paint"]>

/** A rendered feature with strongly-typed `properties`. */
type MapGeoJSONFeature<P extends GeoJSON.GeoJsonProperties = GeoJSON.GeoJsonProperties> = Omit<
  MapLibreGL.MapGeoJSONFeature,
  "properties"
> & { properties: P }

/** Event payload passed to MapGeoJSON interaction callbacks. */
type MapGeoJSONEvent<P extends GeoJSON.GeoJsonProperties = GeoJSON.GeoJsonProperties> = {
  /** The feature under the cursor, with its typed GeoJSON properties. */
  feature: MapGeoJSONFeature<P>
  /** Longitude of the cursor at the time of the event. */
  longitude: number
  /** Latitude of the cursor at the time of the event. */
  latitude: number
  /** The underlying MapLibre mouse event for advanced use cases. */
  originalEvent: MapLibreGL.MapLayerMouseEvent
}

type MapGeoJSONProps<P extends GeoJSON.GeoJsonProperties = GeoJSON.GeoJsonProperties> = {
  /** GeoJSON data (FeatureCollection, Feature, Geometry) or a URL to fetch it from. */
  data: MapGeoJSONData<P>
  /** Optional unique identifier prefix for the source/layers. Auto-generated if not provided. */
  id?: string
  /**
   * Feature property to promote to the feature `id`. Required for hover
   * feature-state (`fillHoverPaint`) and stable `onHover`/`onClick` payloads.
   */
  promoteId?: string
  /**
   * Paint for the polygon fill layer. Merged on top of a theme-aware monochrome
   * surface tone (`fill-color`). Pass `false` to omit the fill layer entirely
   * (e.g. outlines only).
   */
  fillPaint?: MapFillPaint | false
  /**
   * Paint for the outline layer. Merged on top of a hairline default
   * (`line-color` = a near-surface neutral, `line-width` = 0.5) for thin
   * separators. Override `line-color` if your container differs, or pass
   * `false` to omit the layer.
   */
  linePaint?: MapLinePaint | false
  /**
   * Paint merged onto the fill layer for the feature under the cursor, applied
   * as a `case` expression keyed on hover feature-state. Requires `promoteId`.
   */
  fillHoverPaint?: MapFillPaint
  /** Callback when a feature is clicked. */
  onClick?: (e: MapGeoJSONEvent<P>) => void
  /** Callback fired when the hovered feature changes; `null` when the cursor leaves. */
  onHover?: (e: MapGeoJSONEvent<P> | null) => void
  /** Whether features respond to mouse events (default: false). */
  interactive?: boolean
  /** Optional MapLibre layer id to insert the layers before (z-order control). */
  beforeId?: string
}

// Monochrome defaults: a neutral-gray fill (hex of the grayscale chart tokens)
// with a fixed near-surface line for thin separators. Colors are hardcoded (not
// theme tokens), tuned for a typical light/dark surface. Override via
// `fillPaint` / `linePaint`.
const GEOJSON_DEFAULT_COLORS = {
  light: { fill: "#d4d4d4", line: "#ffffff" },
  dark: { fill: "#404040", line: "#171717" },
} satisfies Record<Theme, { fill: string; line: string }>

/**
 * Renders arbitrary GeoJSON as fill + outline layers on the map. Composes like
 * `MapRoute` / `MapArc` — drop it inside `<Map>` (typically with `blank`) for
 * choropleths and region/data maps. For full control over expressions and
 * multiple layers, manage layers directly via `useMap()` instead.
 */
function MapGeoJSON<P extends GeoJSON.GeoJsonProperties = GeoJSON.GeoJsonProperties>({
  data,
  id: propId,
  promoteId,
  fillPaint,
  linePaint,
  fillHoverPaint,
  onClick,
  onHover,
  interactive = false,
  beforeId,
}: MapGeoJSONProps<P>) {
  const { map, isLoaded, resolvedTheme } = useMap()
  const autoId = useId()
  const id = propId ?? autoId
  const sourceId = `geojson-source-${id}`
  const fillLayerId = `geojson-fill-${id}`
  const lineLayerId = `geojson-line-${id}`

  const defaults = GEOJSON_DEFAULT_COLORS[resolvedTheme]

  const showFill = fillPaint !== false
  const showLine = linePaint !== false

  const mergedFillPaint = useMemo(
    () => mergeHoverPaint({ "fill-color": defaults.fill, ...(fillPaint || {}) }, fillHoverPaint),
    [defaults.fill, fillPaint, fillHoverPaint],
  )
  const mergedLinePaint = useMemo(
    () => ({
      "line-color": defaults.line,
      "line-width": 0.5,
      ...(linePaint || {}),
    }),
    [defaults.line, linePaint],
  )
  const latestRef = useRef({ onClick, onHover })
  latestRef.current = { onClick, onHover }
  const dataRef = useRef(data)
  dataRef.current = data

  // Add source on mount.
  useEffect(() => {
    if (!isLoaded || !map) return

    map.addSource(sourceId, {
      type: "geojson",
      data: dataRef.current,
      ...(promoteId ? { promoteId } : {}),
    })

    return () => {
      try {
        if (map.getLayer(lineLayerId)) map.removeLayer(lineLayerId)
        if (map.getLayer(fillLayerId)) map.removeLayer(fillLayerId)
        if (map.getSource(sourceId)) map.removeSource(sourceId)
      } catch {
        // style may be mid-reload
      }
    }
  }, [isLoaded, map, sourceId, fillLayerId, lineLayerId, promoteId])

  // Sync data when it changes.
  useEffect(() => {
    if (!isLoaded || !map) return
    const source = map.getSource(sourceId) as MapLibreGL.GeoJSONSource | undefined
    source?.setData(data as never)
  }, [isLoaded, map, data, sourceId])

  // Sync layers and paint when visibility or styling changes.
  useEffect(() => {
    if (!isLoaded || !map) return

    const source = map.getSource(sourceId)
    if (!source) return

    if (showFill && !map.getLayer(fillLayerId)) {
      map.addLayer(
        {
          id: fillLayerId,
          type: "fill",
          source: sourceId,
          paint: mergedFillPaint,
        },
        beforeId,
      )
    } else if (!showFill && map.getLayer(fillLayerId)) {
      map.removeLayer(fillLayerId)
    }

    if (showLine && !map.getLayer(lineLayerId)) {
      map.addLayer(
        {
          id: lineLayerId,
          type: "line",
          source: sourceId,
          paint: mergedLinePaint,
        },
        beforeId,
      )
    } else if (!showLine && map.getLayer(lineLayerId)) {
      map.removeLayer(lineLayerId)
    }

    if (showFill && map.getLayer(fillLayerId)) {
      for (const [key, value] of Object.entries(mergedFillPaint)) {
        map.setPaintProperty(fillLayerId, key as keyof MapFillPaint, value as never)
      }
    }
    if (showLine && map.getLayer(lineLayerId)) {
      for (const [key, value] of Object.entries(mergedLinePaint)) {
        map.setPaintProperty(lineLayerId, key as keyof MapLinePaint, value as never)
      }
    }
  }, [
    isLoaded,
    map,
    sourceId,
    fillLayerId,
    lineLayerId,
    showFill,
    showLine,
    mergedFillPaint,
    mergedLinePaint,
    beforeId,
  ])

  // Interaction handlers (bound to the fill layer).
  useEffect(() => {
    if (!isLoaded || !map || !interactive || !showFill) return

    let hoveredId: string | number | null = null

    const setHover = (next: string | number | null) => {
      if (next === hoveredId) return
      const sourceExists = !!map.getSource(sourceId)
      if (hoveredId != null && sourceExists) {
        map.setFeatureState({ source: sourceId, id: hoveredId }, { hover: false })
      }
      hoveredId = next
      if (next != null && sourceExists) {
        map.setFeatureState({ source: sourceId, id: next }, { hover: true })
      }
    }

    const handleMouseMove = (e: MapLibreGL.MapLayerMouseEvent) => {
      const feature = e.features?.[0]
      if (!feature) return
      map.getCanvas().style.cursor = "pointer"

      const featureId = feature.id
      if (featureId === hoveredId) return
      setHover(featureId ?? null)
      latestRef.current.onHover?.({
        feature: feature as unknown as MapGeoJSONFeature<P>,
        longitude: e.lngLat.lng,
        latitude: e.lngLat.lat,
        originalEvent: e,
      })
    }

    const handleMouseLeave = () => {
      setHover(null)
      map.getCanvas().style.cursor = ""
      latestRef.current.onHover?.(null)
    }

    const handleClick = (e: MapLibreGL.MapLayerMouseEvent) => {
      const feature = e.features?.[0]
      if (!feature) return
      latestRef.current.onClick?.({
        feature: feature as unknown as MapGeoJSONFeature<P>,
        longitude: e.lngLat.lng,
        latitude: e.lngLat.lat,
        originalEvent: e,
      })
    }

    map.on("mousemove", fillLayerId, handleMouseMove)
    map.on("mouseleave", fillLayerId, handleMouseLeave)
    map.on("click", fillLayerId, handleClick)

    return () => {
      map.off("mousemove", fillLayerId, handleMouseMove)
      map.off("mouseleave", fillLayerId, handleMouseLeave)
      map.off("click", fillLayerId, handleClick)
      setHover(null)
      map.getCanvas().style.cursor = ""
    }
  }, [isLoaded, map, fillLayerId, sourceId, interactive, showFill])

  return null
}

export type { MapGeoJSONEvent }
export { MapControls, MapGeoJSON, MapPopup, MapView as Map }

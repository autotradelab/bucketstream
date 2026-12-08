import { EmptyState } from "@astryxdesign/core/EmptyState"
import { Heading } from "@astryxdesign/core/Heading"
import { VStack } from "@astryxdesign/core/Layout"
import { Text } from "@astryxdesign/core/Text"
import type { FeatureCollection, MultiPolygon, Polygon } from "geojson"
import type { FillLayerSpecification } from "maplibre-gl"
import { Component, type ReactNode, useMemo, useState } from "react"
import boundaries from "../assets/world-countries-110m.json"
import type { BreakdownRow } from "../lib/api"
import { number } from "../lib/range"
import type { Measure } from "../lib/reporting"
import { MapControls, MapGeoJSON, type MapGeoJSONEvent, MapPopup, Map as MapView } from "./ui/map"

type Props = { rows: BreakdownRow[]; measure: Measure; label: string }
type Country = { name: string; code: string | null }
type CountryTraffic = Country & { count: number; intensity: number }
const countries = boundaries.features as FeatureCollection<
  Polygon | MultiPolygon,
  Country
>["features"]
type CountrySelection = Country & { longitude: number; latitude: number }

// MapLibre evaluates layer colors in WebGL, outside the CSS cascade.
const fillPaint: FillLayerSpecification["paint"] = {
  "fill-color": [
    "case",
    ["==", ["get", "count"], 0],
    "#e5e7eb",
    ["interpolate", ["linear"], ["get", "intensity"], 0, "#c9e2ff", 1, "#003978"],
  ],
  "fill-opacity": 1,
}
const hoverPaint = { "fill-opacity": 0.78 }
const linePaint = { "line-color": "#ffffff", "line-width": 0.65 }

export default function WorldMap(props: Props) {
  return (
    <MapErrorBoundary>
      <CountryMap {...props} />
    </MapErrorBoundary>
  )
}

function CountryMap({ rows, measure, label }: Props) {
  const [selected, setSelected] = useState<CountrySelection>()
  const counts = useMemo(
    () => new Map(rows.map((row) => [row.label, row[measure] ?? 0])),
    [rows, measure],
  )
  const data = useMemo<FeatureCollection<Polygon | MultiPolygon, CountryTraffic>>(() => {
    const max = Math.max(1, ...counts.values())
    return {
      type: "FeatureCollection",
      features: countries.map((feature) => {
        const count = counts.get(feature.properties.code ?? "") ?? 0
        return {
          ...feature,
          properties: { ...feature.properties, count, intensity: Math.sqrt(count / max) },
        }
      }),
    }
  }, [counts])

  function selectCountry({ feature, longitude, latitude }: MapGeoJSONEvent<CountryTraffic>) {
    const { name, code } = feature.properties
    setSelected({ name, code, longitude, latitude })
  }

  return (
    <VStack role="group" aria-label={`${label} by country`} gap={2}>
      <MapView
        blank
        className="h-80 min-w-0 overflow-hidden rounded-lg bg-muted/50"
        bounds={[
          [-179, -58],
          [179, 82],
        ]}
        fitBoundsOptions={{ padding: 12 }}
        minZoom={-1}
        maxZoom={7}
        scrollZoom={false}
        dragRotate={false}
        touchPitch={false}
        attributionControl={false}
        fadeDuration={0}
      >
        <MapGeoJSON<CountryTraffic>
          data={data}
          promoteId="name"
          fillPaint={fillPaint}
          fillHoverPaint={hoverPaint}
          linePaint={linePaint}
          interactive
          onClick={selectCountry}
        />
        {selected ? (
          <MapPopup
            longitude={selected.longitude}
            latitude={selected.latitude}
            onClose={() => setSelected(undefined)}
            closeOnClick={false}
            focusAfterOpen={false}
            closeButton
          >
            <VStack gap={1}>
              <Heading level={4}>{selected.name}</Heading>
              <Text type="supporting" hasTabularNumbers>
                {number.format(counts.get(selected.code ?? "") ?? 0)} {label.toLowerCase()}
              </Text>
            </VStack>
          </MapPopup>
        ) : null}
        <MapControls />
      </MapView>
      <Text type="supporting" color="secondary">
        Darker blue indicates more {label.toLowerCase()}. Gray indicates zero.
      </Text>
    </VStack>
  )
}

class MapErrorBoundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false }

  static getDerivedStateFromError() {
    return { failed: true }
  }

  render() {
    return this.state.failed ? (
      <EmptyState title="Map unavailable. Use the Countries tab to view counts." isCompact />
    ) : (
      this.props.children
    )
  }
}

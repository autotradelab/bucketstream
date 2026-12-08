export interface Campaign {
  source: string | null
  medium: string | null
  name: string | null
  content: string | null
  term: string | null
}

export interface EventPayload {
  domain: string
  name: string
  url: string
  event_id: string
  visitor_id?: string
  referrer: string
  campaign: Campaign
}

export interface TrackerConfig {
  domain: string
  endpoint: URL
  visitors: boolean
  referrer: string
}

export type Track = (name: string) => Promise<Response | undefined>

export interface Bucketstream {
  track: Track
  initialized: true
}

declare global {
  interface Window {
    bucketstream?: Bucketstream
  }
}

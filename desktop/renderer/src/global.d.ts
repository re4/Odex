import type { OdexApi } from './lib/bridge'

declare global {
  interface Window {
    odex: OdexApi
  }
}

export {}

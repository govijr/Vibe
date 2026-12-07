import { VibeStore } from 'app-vibestore'
import { Host } from './host'
import { Store } from './store'
import type { Session } from './session'

export type Pairing = { origin: string; credential: string }

export const PAIRING = 'pairing'
export function savedPairing(): Pairing | undefined {
  try {
    const text = VibeStore.readSecret(PAIRING)
    const value = text ? JSON.parse(text) as Pairing : undefined
    return value?.origin && value.credential ? value : undefined
  } catch { return undefined }
}

export function open({ origin, credential }: Pairing): Session {
  const api = new Host(origin, credential)
  // One cache per paired computer.
  return { api, store: new Store(api, credential.split('.')[0] ?? 'host') }
}


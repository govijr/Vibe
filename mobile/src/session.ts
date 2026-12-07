import type { Chat, ConfigKind } from './host'
import type { Host } from './host'
import type { Store } from './store'

export type Session = { api: Host; store: Store; preview?: boolean }
export type Picks = Record<string, Partial<Record<ConfigKind, string>>>
export const message = (error: unknown) => error instanceof Error ? error.message : String(error)
export const busy = (chat?: Chat) => !!chat && ['starting', 'opening', 'loading', 'working'].includes(chat.status)

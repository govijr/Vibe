// Everything the app fetches lives here, keyed by what it is, saved to the
// phone so the app opens instantly, and refetched only when the host's change
// feed says its topic changed. Nothing polls on a timer.
import { useCallback, useEffect, useReducer, useRef } from 'react'
import { VibeStore } from 'app-vibestore'
import { Host, HostError } from './host'

interface Entry {
  value: unknown
  /** Topics that make this entry stale; see docs/protocol.md. */
  topics: string[]
  stale: boolean
}

type Loader<T> = (previous: T | undefined) => Promise<T>

/** Entries bigger than this stay in memory only. */
const PERSIST_LIMIT = 400_000

export class Store {
  private entries = new Map<string, Entry>()
  private listeners = new Map<string, Set<() => void>>()
  private loaders = new Map<string, Loader<unknown>>()
  private inflight = new Map<string, Promise<unknown>>()
  private versions = new Map<string, number>()
  private mounted = new Map<string, number>()
  private status = new Set<() => void>()
  private saveTimer: ReturnType<typeof setTimeout> | undefined
  private running = false
  online = true
  lastError = ''

  constructor(readonly api: Host, private readonly scope: string, private readonly persistent = true) {
    if (!persistent) return
    try {
      const saved = VibeStore.read(this.cacheKey)
      if (saved) {
        for (const [key, entry] of Object.entries(JSON.parse(saved) as Record<string, Entry>)) {
          // Cached data shows at once but is checked again before it's trusted.
          this.entries.set(key, { ...entry, stale: true })
        }
      }
    } catch { /* a cache is only a cache */ }
  }

  private get cacheKey() { return 'cache-' + this.scope }

  get<T>(key: string): T | undefined {
    return this.entries.get(key)?.value as T | undefined
  }

  isStale(key: string) {
    return this.entries.get(key)?.stale ?? true
  }

  set<T>(key: string, value: T, topics: string[]) {
    this.versions.set(key, (this.versions.get(key) ?? 0) + 1)
    this.entries.set(key, { value, topics, stale: false })
    this.notify(key)
    this.scheduleSave()
  }

  /** Change a cached value in place, e.g. right after a mutation. */
  update<T>(key: string, change: (value: T | undefined) => T | undefined) {
    const entry = this.entries.get(key)
    const value = change(entry?.value as T | undefined)
    if (value === undefined) return
    this.entries.set(key, { value, topics: entry?.topics ?? [], stale: entry?.stale ?? false })
    this.notify(key)
  }

  subscribe(key: string, listener: () => void) {
    let set = this.listeners.get(key)
    if (!set) this.listeners.set(key, set = new Set())
    set.add(listener)
    return () => { set.delete(listener) }
  }

  onStatus(listener: () => void) {
    this.status.add(listener)
    return () => { this.status.delete(listener) }
  }

  private notify(key: string) {
    for (const listener of this.listeners.get(key) ?? []) listener()
  }

  private setOnline(online: boolean, error = '') {
    if (this.online === online && this.lastError === error) return
    this.online = online
    this.lastError = error
    for (const listener of this.status) listener()
  }

  /** Register what's on screen: mounted keys refetch as soon as they go stale. */
  mount(key: string, topics: string[], loader: Loader<unknown>) {
    this.loaders.set(key, loader)
    const entry = this.entries.get(key)
    if (entry) entry.topics = topics
    else this.entries.set(key, { value: undefined, topics, stale: true })
    this.mounted.set(key, (this.mounted.get(key) ?? 0) + 1)
    if (this.isStale(key)) this.load(key).catch(() => {})
    return () => {
      const count = (this.mounted.get(key) ?? 1) - 1
      if (count > 0) this.mounted.set(key, count)
      else this.mounted.delete(key)
    }
  }

  /** Fetch now, sharing a request already in flight. */
  load(key: string): Promise<unknown> {
    const running = this.inflight.get(key)
    if (running) return running
    const loader = this.loaders.get(key)
    if (!loader) return Promise.resolve(undefined)
    const entry = this.entries.get(key)
    const version = this.versions.get(key) ?? 0
    const request = loader(entry?.value)
      .then(value => {
        const current = this.entries.get(key)
        if ((this.versions.get(key) ?? 0) === version) this.set(key, value, current?.topics ?? entry?.topics ?? [])
        this.setOnline(true)
        return value
      })
      .catch(error => {
        const offline = error instanceof HostError && error.offline
        this.setOnline(!offline, error instanceof Error ? error.message : String(error))
        throw error
      })
      .finally(() => {
        this.inflight.delete(key)
        if ((this.versions.get(key) ?? 0) !== version && this.isStale(key) && this.mounted.has(key)) this.load(key).catch(() => {})
      })
    this.inflight.set(key, request)
    return request
  }

  /** Mark everything under these topics stale and refetch what's on screen. */
  invalidate(topics: string[] | 'all') {
    const all = topics === 'all'
    const wanted = new Set(all ? [] : topics)
    for (const [key, entry] of this.entries) {
      if (!all && !entry.topics.some(topic => wanted.has(topic))) continue
      entry.stale = true
      this.versions.set(key, (this.versions.get(key) ?? 0) + 1)
      if (this.mounted.has(key)) this.load(key).catch(() => {})
    }
  }

  /** Follow the host's change feed until stopped. */
  async follow() {
    if (this.running) return
    this.running = true
    let since = 0
    let epoch = ''
    let backoff = 1_000
    while (this.running) {
      try {
        const batch = await this.api.changes(since, epoch, since === 0 ? 0 : 20)
        if (!this.running) break
        backoff = 1_000
        this.setOnline(true)
        if (batch.reset) {
          if (since !== 0 || epoch !== '') this.invalidate('all')
        } else if (batch.changed.length) {
          this.invalidate(batch.changed)
        }
        since = batch.seq
        epoch = batch.epoch
      } catch (error) {
        if (!this.running) break
        const offline = !(error instanceof HostError) || error.offline
        this.setOnline(!offline, error instanceof Error ? error.message : String(error))
        await new Promise<void>(resolve => { setTimeout(() => resolve(), backoff) })
        backoff = Math.min(backoff * 2, 30_000)
        // After a gap, anything may have changed.
        since = 0
        epoch = ''
        this.invalidate('all')
      }
    }
  }

  stop() {
    this.running = false
    this.save()
  }

  /** Forget this host's cache, as when unpairing. */
  clear() {
    this.stop()
    this.entries.clear()
    try { if (this.persistent) VibeStore.remove(this.cacheKey) } catch { /* nothing saved */ }
  }

  private scheduleSave() {
    if (!this.persistent) return
    if (this.saveTimer) return
    this.saveTimer = setTimeout(() => { this.saveTimer = undefined; this.save() }, 1_500)
  }

  private save() {
    if (!this.persistent) return
    const out: Record<string, Entry> = {}
    for (const [key, entry] of this.entries) {
      if (entry.value === undefined) continue
      const text = JSON.stringify(entry.value)
      if (text.length > PERSIST_LIMIT) continue
      out[key] = entry
    }
    try { VibeStore.write(this.cacheKey, JSON.stringify(out)) } catch { /* disk full: memory only */ }
  }
}

/**
 * Cached data for `key`, refetched when any of `topics` changes. Shows the
 * cache at once; `loading` is true only when there is nothing to show yet.
 */
export function useQuery<T>(store: Store, key: string | undefined, topics: string[], loader: Loader<T>) {
  const [, rerender] = useReducer((count: number) => count + 1, 0)
  const loaderRef = useRef(loader)
  loaderRef.current = loader
  const topicKey = topics.join('|')
  useEffect(() => {
    if (!key) return
    const unsubscribe = store.subscribe(key, rerender)
    const unmount = store.mount(key, topicKey.split('|').filter(Boolean),
      previous => loaderRef.current(previous as T | undefined))
    return () => { unsubscribe(); unmount() }
  }, [store, key, topicKey])
  const refresh = useCallback(() => key ? store.load(key) : Promise.resolve(undefined), [store, key])
  const data = key ? store.get<T>(key) : undefined
  return { data, loading: !!key && data === undefined, refresh }
}

/** Whether the host is reachable, and the last error if not. */
export function useOnline(store: Store) {
  const [, rerender] = useReducer((count: number) => count + 1, 0)
  useEffect(() => store.onStatus(rerender), [store])
  return { online: store.online, error: store.lastError }
}

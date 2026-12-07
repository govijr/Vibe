// The Vibe protocol client. See docs/protocol.md for every method and topic.

export interface Project {
  id: string
  name: string
  path?: string
  /** How the desktop's switcher lists it. */
  kind?: 'folder' | 'worktree' | 'codex' | 'claude'
  branch?: string | null
  /** What the switcher calls a worktree: its branch, or its folder. */
  label?: string | null
  /** The folder a worktree belongs to. */
  parent?: string | null
  /** Open as a workspace on the desktop. */
  open?: boolean
}
/** A model, effort or mode an agent offers. */
export interface Choice { id: string; name: string; description?: string | null; group?: string | null }
/** What an agent offers and which is on (`agents.list` config, `chat.get` config). */
export interface AgentConfig {
  models?: Choice[]
  model?: string | null
  efforts?: Choice[]
  effort?: string | null
  modes?: Choice[]
  mode?: string | null
}
export type ConfigKind = 'model' | 'effort' | 'mode'
export interface Agent { id: string; name: string; config?: AgentConfig | null }
export interface Approval {
  id: string
  title: string
  turn?: number
  item?: number
  options: { id: string; label: string }[]
}
export interface Tool { id?: string; title?: string; status?: string }
export interface PlanEntry { content: string; status: string }
export interface Turn {
  prompt: string
  text?: string
  thought?: string
  plan?: PlanEntry[] | null
  tools?: Tool[]
}
/** One of the agent's own slash commands. */
export interface Command { name: string; description: string; hint?: string | null }

/** A conversation as lists show it (`chats.list`, `live.list`). */
export interface Chat {
  id: string
  project?: string
  project_name?: string | null
  title?: string | null
  status: string
  agent: string
  session?: string | null
  error?: string | null
  pending_approvals: Approval[]
  total?: number
  rev?: number
  updated?: number
  live?: boolean
  config?: AgentConfig | null
}

/** A conversation with turns from `offset` on (`chat.get`). */
export interface ChatDetail extends Chat {
  offset: number
  turns: Turn[]
  commands?: Command[]
}

export interface HistoryItem {
  id: string
  kind: 'chat' | 'transcript'
  title?: string | null
  updated?: number
  agent?: string
  session?: string | null
  status?: string
  live?: boolean
}

export interface Named { name: string; description: string }
/** What the composer offers for `@` and `/` (`complete.index`). */
export interface Index { files: string[]; truncated: boolean; skills: Named[]; actions: Named[] }

export interface Hello {
  protocol: number
  epoch: string
  seq: number
  build: string
  terminal: boolean
  methods: string[]
}

export interface ChangeBatch { epoch: string; seq: number; changed: string[]; reset?: boolean }

export interface DesktopStatus { enabled: boolean; connected: boolean; desktops?: number }
export interface Entry { name: string; directory: boolean }
export interface Preview { name: string; share_url: string }

export interface Branch { name: string; current: boolean; worktree?: string | null }
/** `git.branches` */
export interface Branches { repo: boolean; current?: string | null; branches: Branch[]; dirty?: number }

/** A shell the host keeps for this phone (`pty.list`). */
export interface Shell { id: string; title: string; running: boolean; exit_code: number | null; created: number }
/** A run of same-styled text. Colours are 0xRRGGBB or null for the default; f: 1 bold, 2 dim, 4 italic, 8 underline. */
export interface Run { t: string; fg: number | null; bg: number | null; f: number }
/** `pty.screen` */
export interface Screen {
  id: string
  title: string
  cols: number
  rows: number
  running: boolean
  exit_code: number | null
  cursor: { row: number; col: number; visible: boolean }
  lines: Run[][]
  history: number
  offset: number
  alt: boolean
  app_cursor: boolean
  bracketed_paste: boolean
}

export interface Job {
  id: string
  command: string
  running: boolean
  output?: string
  exit_code: number | null
}

export class HostError extends Error {
  constructor(message: string, readonly status?: number) { super(message) }
  /** The host couldn't be reached at all, as opposed to refusing a request. */
  get offline() { return this.status === undefined }
}

function timeout<T>(promise: Promise<T>, ms: number): Promise<T> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new HostError("Vibe Host didn't answer.")), ms)
    promise.then(
      value => { clearTimeout(timer); resolve(value) },
      error => { clearTimeout(timer); reject(error) },
    )
  })
}

export class Host {
  readonly origin: string
  readonly credential: string

  constructor(origin: string, credential: string) {
    this.origin = origin.trim().replace(/\/$/, '')
    this.credential = credential.trim()
    // Plain HTTP only for this device's own loopback, as in the simulator.
    const secure = /^https:\/\/[a-z0-9.-]+(?::[0-9]+)?$/i.test(this.origin)
    const loopback = /^http:\/\/(127\.0\.0\.1|localhost)(?::[0-9]+)?$/i.test(this.origin)
    if (!secure && !loopback) {
      throw new Error('Enter the HTTPS address of your Vibe Host.')
    }
  }

  private async request(path: string, init?: { method: 'POST'; body: string }, ms = 15_000) {
    let response: Awaited<ReturnType<typeof fetch>>
    try {
      response = await timeout(fetch(this.origin + path, {
        ...init,
        headers: { 'Authorization': 'Bearer ' + this.credential, 'Content-Type': 'application/json' },
      }), ms)
    } catch (error) {
      if (error instanceof HostError) throw error
      throw new HostError("Can't reach your computer. Check that Tailscale is on.")
    }
    if (!response.ok) {
      let message = `Vibe Host returned ${response.status}.`
      try {
        const body = await response.json() as { error?: string }
        if (body.error) message = body.error
      } catch { /* not JSON */ }
      throw new HostError(message, response.status)
    }
    return response
  }

  async call<T>(method: string, params: Record<string, unknown> = {}): Promise<T> {
    const response = await this.request('/v1/call', { method: 'POST', body: JSON.stringify({ ...params, method }) })
    return (await response.json() as { result: T }).result
  }

  /** A call that changes something; safe to retry, see "Mutations". */
  mutate<T>(method: string, params: Record<string, unknown> = {}): Promise<T> {
    const request_id = `${Date.now()}-${Math.random().toString(36).slice(2)}`
    return this.call(method, { ...params, request_id })
  }

  /** The change feed: waits up to `wait` seconds for a change after `since`. */
  async changes(since: number, epoch: string, wait = 20): Promise<ChangeBatch> {
    const query = `since=${since}&epoch=${encodeURIComponent(epoch)}&wait=${wait}`
    const response = await this.request('/v1/changes?' + query, undefined, (wait + 15) * 1000)
    return await response.json() as unknown as ChangeBatch
  }

  async text(project: string, path: string): Promise<string> {
    const response = await this.request('/v1/file?project=' + encodeURIComponent(project) + '&path=' + encodeURIComponent(path))
    const text = await response.text()
    if (text.includes('\u0000')) throw new Error('This file is binary.')
    return text.slice(0, 100_000)
  }
}

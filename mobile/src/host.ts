export interface Project { id: string; name: string }
export interface Agent { id: string; name: string }
export interface Approval {
  id: string
  title: string
  turn?: number
  item?: number
  options: { id: string; label: string }[]
}
export interface Chat {
  id: string
  title?: string
  status: string
  agent: string
  busy?: boolean
  session?: string
  source?: string
  error?: string
  pending_approvals: Approval[]
  offset?: number
  total?: number
  turns?: {
    prompt: string
    text?: string
    thought?: string
    plan?: { content: string; status: string }[]
    items?: { kind: string; text?: string; title?: string }[]
    tools?: { title?: string; status?: string }[]
  }[]
}

export interface Job {
  id: string
  command: string
  running: boolean
  output?: string
  exit_code: number | null
}

export class Host {
  constructor(private origin: string, private credential: string) {
    this.origin = origin.trim().replace(/\/$/, '')
    this.credential = credential.trim()
    if (!/^https:\/\/[a-z0-9.-]+(?::[0-9]+)?$/i.test(this.origin)) {
      throw new Error('Enter the HTTPS address of your Vibe Host.')
    }
  }

  private async request(path: string, init?: { method: 'POST'; body: string }) {
    const response = await fetch(this.origin + path, {
      ...init,
      headers: { 'Authorization': 'Bearer ' + this.credential, 'Content-Type': 'application/json' },
    })
    if (!response.ok) {
      const body = await response.json() as { error?: string }
      throw new Error(body.error ?? `Host returned ${response.status}`)
    }
    return response
  }

  async call<T>(method: string, params: Record<string, unknown> = {}): Promise<T> {
    const response = await this.request('/v1/call', { method: 'POST', body: JSON.stringify({ ...params, method }) })
    return (await response.json() as { result: T }).result
  }

  mutate<T>(method: string, params: Record<string, unknown> = {}): Promise<T> {
    const request_id = `${Date.now()}-${Math.random().toString(36).slice(2)}`
    return this.call(method, { ...params, request_id })
  }

  async text(project: string, path: string): Promise<string> {
    const response = await this.request('/v1/file?project=' + encodeURIComponent(project) + '&path=' + encodeURIComponent(path))
    const text = await response.text()
    if (text.includes('\u0000')) throw new Error('This file is binary.')
    return text.slice(0, 100_000)
  }
}

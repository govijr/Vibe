// An entirely local host for inspecting the mobile UI. No request reaches a server.
import { Host } from './host'
import type { AgentConfig, ChatDetail, Project } from './host'
import { Store } from './store'
import type { HostTheme } from './theme'

const config: AgentConfig = {
  models: [{ id: 'sample', name: 'Sample model' }, { id: 'fast', name: 'Fast model' }], model: 'sample',
  efforts: [{ id: 'medium', name: 'Medium' }, { id: 'high', name: 'High' }], effort: 'medium',
  modes: [{ id: 'build', name: 'Build' }, { id: 'ask', name: 'Ask' }], mode: 'build',
}
const projects: Project[] = [{ id: 'gx', name: 'gx', branch: 'main', open: true }, { id: 'studio', name: 'studio', branch: 'main' }]

export class PreviewHost extends Host {
  private chats = new Map<string, ChatDetail>()
  private branch = 'main'
  private next = 1
  private shell = false
  private theme: HostTheme = { appearance: 'light', dark: false, palette: null, custom: { bg: 0x101418, fg: 0xe8ecef, accent: 0x3ddc97 } }
  onChange: (topics: string[]) => void = () => {}

  constructor() {
    super('http://localhost', 'preview')
    this.chats.set('sample-chat', { id: 'sample-chat', project: 'gx', title: 'Greeting', agent: 'preview', status: 'ready', pending_approvals: [], offset: 0, config, updated: Math.floor(Date.now() / 1000), turns: [{ prompt: 'Hi', thought: 'A friendly greeting deserves a friendly reply.', text: 'Hi! What can I help you with today?' }] })
    this.chats.set('sample-work', { id: 'sample-work', project: 'gx', title: 'Fix the flaky login test', agent: 'preview', status: 'ready', pending_approvals: [], offset: 0, config, updated: Math.floor(Date.now() / 1000) - 3600, turns: [{
      prompt: 'The login test fails about one run in ten. Can you find out why and fix it?',
      thought: 'Flaky tests usually come from timing. I should look at how the test waits for the session.',
      plan: [{ content: 'Reproduce the failure', status: 'completed' }, { content: 'Find the race', status: 'completed' }, { content: 'Fix and run the suite', status: 'completed' }],
      tools: [{ title: 'Read src/auth/session.ts', status: 'completed' }, { title: 'Run npm test -- login (20 times)', status: 'completed' }, { title: 'Edit src/auth/session.ts', status: 'completed' }, { title: 'Run npm test', status: 'completed' }],
      text: '## Found it\n\nThe test checked the session **before** the token refresh finished, so it passed only when the refresh happened to win the race.\n\nI made `refresh()` return its promise and awaited it:\n\n```ts\nexport async function signIn(user: User) {\n  const session = await createSession(user)\n  await session.refresh()\n  return session\n}\n```\n\n- [x] 20 runs of `login.test.ts` pass\n- [x] The full suite passes\n\n> Worth a look: `logout()` has the same pattern.',
    }] })
  }

  async call<T>(method: string, params: Record<string, unknown> = {}): Promise<T> {
    const project = String(params.project ?? 'gx')
    const id = String(params.id ?? '')
    let value: unknown
    switch (method) {
      case 'host.hello': value = { protocol: 2, methods: ['complete.index', 'git.branches', 'chat.warm', 'pty.open'] }; break
      case 'theme.get': value = this.theme; break
      case 'theme.set': {
        const palettes: Record<string, [number, number, number]> = {
          paper: [0xf5efe3, 0x3a3128, 0xc0612b], mist: [0xedf1f5, 0x1e2833, 0x2f74d0],
          rose: [0xfaf1f2, 0x3b2a2f, 0xcf3f68], midnight: [0x0e1320, 0xd9e0ee, 0x6aa4ff],
          graphite: [0x1a1a1a, 0xe4e4e4, 0xf2a33a], forest: [0x111d17, 0xd5e4d9, 0x58cf94],
          dusk: [0x1c1828, 0xe2dcf0, 0xb996ff], linen: [0xf8f4eb, 0x343a46, 0x008da3],
          mint: [0xeff8f4, 0x29443d, 0x008c70], buttercream: [0xfaf0d8, 0x504033, 0xc6532d],
          lavender: [0xf4f0fa, 0x403650, 0x8055bd], noir: [0x101012, 0xf0f0f0, 0xef3945],
          sonoran: [0x1c1715, 0xe7d8c6, 0xeca754], ocean: [0x17232e, 0xdce9ee, 0x57c4d8],
          ember: [0x281b20, 0xf0dfe0, 0xef8793],
        }
        const appearance = String(params.appearance)
        const custom = (params.custom as HostTheme['custom']) ?? this.theme.custom!
        const preset = palettes[appearance]
        const palette = appearance === 'custom' ? custom : preset ? { bg: preset[0], fg: preset[1], accent: preset[2] } : null
        const bg = palette?.bg ?? 0xffffff
        const dark = appearance === 'dark' || !!palette && ((bg >>> 16 & 255) * 0.2126 + (bg >>> 8 & 255) * 0.7152 + (bg & 255) * 0.0722) / 255 < 0.45
        value = this.theme = { appearance, custom, palette, dark }
        break
      }
      case 'projects.list': value = { projects, terminal: true }; break
      case 'agents.list': value = [{ id: 'preview', name: 'Preview agent', config }]; break
      case 'desktop.status': value = { enabled: true, connected: true }; break
      case 'live.list': value = []; break
      case 'history.list': value = [...this.chats.values()].filter(chat => chat.project === project && chat.turns.length).map(chat => ({ ...chat, kind: 'chat', live: true })); break
      case 'chat.get': {
        const chat = this.chats.get(id)
        if (!chat) throw new Error('Sample conversation not found.')
        const from = Number(params.from ?? 0)
        value = { ...chat, offset: from, turns: chat.turns.slice(from) }; break
      }
      case 'chat.warm': case 'chat.start': {
        const next = `preview-${this.next++}`
        this.chats.set(next, { id: next, project, agent: 'preview', status: 'ready', pending_approvals: [], offset: 0, turns: [], config: { ...config } })
        value = { id: next }; break
      }
      case 'chat.send': {
        const chat = this.chats.get(id)
        if (!chat) throw new Error('Sample conversation not found.')
        const prompt = String(params.text ?? '')
        chat.title ||= prompt.slice(0, 48)
        chat.updated = Math.floor(Date.now() / 1000)
        chat.turns.push({ prompt, thought: 'This is a sample response for the UI preview.', text: 'This is a sample reply. Use preview mode to explore the conversation layout without connecting to a server.' })
        // Let the composer apply its optimistic update before refreshing it.
        setTimeout(() => this.onChange([`chat:${id}`, `chats:${project}`]), 50)
        value = { id }; break
      }
      case 'chat.config': {
        const chat = this.chats.get(id)
        if (chat) chat.config = { ...chat.config, [String(params.kind)]: params.value }
        value = { id }; break
      }
      case 'chat.stop': case 'chat.approve': case 'chat.reopen': value = { id }; break
      case 'git.diff': value = { repo: true, truncated: false, diff: [
        'diff --git a/src/auth/session.ts b/src/auth/session.ts', 'index 1a2b3c4..5d6e7f8 100644', '--- a/src/auth/session.ts', '+++ b/src/auth/session.ts',
        '@@ -12,7 +12,7 @@ export async function signIn(user: User) {', '   const session = await createSession(user)', '-  session.refresh()', '+  await session.refresh()', '   return session', ' }',
        'diff --git a/src/auth/login.test.ts b/src/auth/login.test.ts', 'new file mode 100644', '--- /dev/null', '+++ b/src/auth/login.test.ts',
        '@@ -0,0 +1,4 @@', "+import { signIn } from './session'", "+test('signs in', async () => {", "+  expect(await signIn(user)).toBeTruthy()", '+})',
      ].join('\n') }; break
      case 'git.branches': value = { repo: true, dirty: 2, current: this.branch, branches: ['main', 'feature/design'].map(name => ({ name, current: name === this.branch })) }; break
      case 'git.switch': this.branch = String(params.branch); value = {}; break
      case 'git.worktree': value = {}; break
      case 'complete.index': value = { files: ['README.md', 'package.json', 'src/', 'src/App.tsx', 'src/auth/', 'src/auth/session.ts', 'src/auth/login.test.ts'], skills: [], actions: [] }; break
      case 'files.list': value = !params.path
        ? { entries: [{ name: 'src', directory: true }, { name: 'docs', directory: true }, { name: 'README.md', directory: false }, { name: 'package.json', directory: false }, { name: 'tsconfig.json', directory: false }, { name: 'bun.lock', directory: false }], total: 6 }
        : { entries: [{ name: 'auth', directory: true }, { name: 'App.tsx', directory: false }, { name: 'logo.svg', directory: false }], total: 3 }; break
      case 'previews.list': value = []; break
      case 'pty.list': value = this.shell ? [{ id: 'shell', title: 'Preview terminal', running: true, exit_code: null }] : []; break
      case 'pty.open': this.shell = true; value = { id: 'shell' }; break
      case 'pty.screen': value = { id: 'shell', title: 'Preview terminal', cols: 80, rows: 24, running: true, exit_code: null, cursor: { row: 2, col: 2, visible: true }, lines: [[{ t: 'Preview terminal — no commands are executed', fg: null, bg: null, f: 0 }], [], [{ t: '$ ', fg: null, bg: null, f: 0 }]], history: 0, offset: 0, alt: false, app_cursor: false, bracketed_paste: false }; break
      case 'pty.resize': case 'pty.input': value = {}; break
      case 'pty.close': this.shell = false; value = { closed: true }; break
      default: throw new Error(`Preview does not support ${method}.`)
    }
    return value as T
  }

  async text(_project: string, path: string): Promise<string> {
    return path.endsWith('.md')
      ? '# Sample project\n\nA small app for trying **Vibe** on your phone.\n\n## Getting started\n\n```sh\nbun install\nbun run dev\n```\n\n- Browse files like on GitHub\n- Review changes file by file\n- Chat with your agent'
      : '// Sample file for the UI preview\nimport { createSession } from "./store"\n\nexport async function signIn(user: User) {\n  const session = await createSession(user)\n  await session.refresh()\n  return session\n}\n'
  }
}

export function previewSession() {
  const api = new PreviewHost()
  const store = new Store(api, 'preview', false)
  api.onChange = topics => store.invalidate(topics)
  return { api, store, preview: true as const }
}

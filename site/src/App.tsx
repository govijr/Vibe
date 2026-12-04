import { useEffect, useState } from 'react'

const EXTENSIONS = 'https://github.com/govijr/gx-extensions'

const COL = 'mx-auto w-full max-w-[640px] px-6 sm:px-8'

const BUILDING: { title: string; body: React.ReactNode }[] = [
  {
    title: 'Code editor.',
    body: 'Syntax highlighting, fast search across the project, and a file tree that follows the agent’s edits as they land.',
  },
  {
    title: 'Terminals.',
    body: 'Real terminals on alacritty’s engine. Run starts your project in its own tab and hands any crash back to the agent in one click.',
  },
  {
    title: 'Git changes.',
    body: (
      <>
        See every change as it happens, then stage, commit and push from the side panel. Each task gets its own worktree on a <code>gx/…</code> branch, so several agents can work at
        once.
      </>
    ),
  },
  {
    title: 'Agents.',
    body: (
      <>
        Pick <a href="https://fx.sh">fx</a>, <a href="https://opencode.ai">OpenCode</a>, Claude Code or Codex for each conversation. vibe speaks the Agent Client Protocol, so every
        agent gets the same tools.
      </>
    ),
  },
  {
    title: 'Split panes.',
    body: 'Side by side or stacked, each with its own agent, folder, terminals and browser. Dock any tool left, right or bottom.',
  },
  {
    title: 'Browser.',
    body: 'A real web view the agent can drive. It opens pages, reads them and clicks through flows while you watch.',
  },
  {
    title: 'iOS and Android simulators.',
    body: 'Run your app on a device next to your code, and let the agent check its work with screenshots.',
  },
  {
    title: 'Remote over SSH.',
    body: 'Work on any machine you can reach over SSH as if it were local. Save profiles, and your Tailscale devices show up on their own.',
  },
  {
    title: 'Extensions.',
    body: (
      <>
        Make vibe your own, like you would VS Code. Install extensions from the catalog, write your own in a few lines, or ask the agent to{' '}
        <a href={EXTENSIONS}>build one for you</a>. Every extension works with every agent.
      </>
    ),
  },
  {
    title: 'Keyboard first.',
    body: (
      <>
        <kbd>⌘K</kbd> finds anything, <kbd>⌘N</kbd> starts a conversation, <kbd>⌘O</kbd> opens a folder. <code>@</code> attaches files, <code>/</code> runs commands, and images
        paste straight into the prompt.
      </>
    ),
  },
  {
    title: 'Small, fast, yours.',
    body: 'About 20 MB, written in Rust and drawn on the GPU. No Electron. Light, dark, seven presets, or your own theme from three colours.',
  },
]

type Platform = 'mac-arm' | 'mac-intel' | 'windows' | 'appimage' | 'deb'

const DOWNLOADS: { id: Platform; name: string; detail: string; icon: 'mac' | 'windows' | 'linux' }[] = [
  { id: 'mac-arm', name: 'Mac', detail: 'Apple silicon', icon: 'mac' },
  { id: 'mac-intel', name: 'Mac', detail: 'Intel', icon: 'mac' },
  { id: 'windows', name: 'Windows', detail: 'x64', icon: 'windows' },
  { id: 'appimage', name: 'Linux', detail: 'AppImage', icon: 'linux' },
  { id: 'deb', name: 'Linux', detail: '.deb', icon: 'linux' },
]

function PlatformIcon({ name }: { name: 'mac' | 'windows' | 'linux' }) {
  if (name === 'linux') return <img className="platform-icon" src="/linux.svg" alt="" />
  return (
    <svg className="platform-icon" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
      {name === 'windows' ? <path d="M3 3h8.5v8.5H3zM12.5 3H21v8.5h-8.5zM3 12.5h8.5V21H3zM12.5 12.5H21V21h-8.5z" /> : (
        <path d="M12.152 6.896c-.948 0-2.415-1.078-3.96-1.04-2.04.027-3.91 1.183-4.961 3.014-2.117 3.675-.546 9.103 1.519 12.09 1.013 1.454 2.208 3.09 3.792 3.039 1.52-.065 2.09-.987 3.935-.987 1.831 0 2.35.987 3.96.948 1.637-.026 2.676-1.48 3.676-2.948 1.156-1.688 1.636-3.325 1.662-3.415-.039-.013-3.182-1.221-3.22-4.857-.026-3.04 2.48-4.494 2.597-4.559-1.429-2.09-3.623-2.324-4.39-2.376-2-.156-3.675 1.09-4.61 1.09zM15.53 3.83c.843-1.012 1.4-2.427 1.245-3.83-1.207.052-2.662.805-3.532 1.818-.78.896-1.338 2.25-1.273 3.714 1.338.104 2.715-.688 3.559-1.701" />
      )}
    </svg>
  )
}

export default function App() {
  const [sizes, setSizes] = useState<Partial<Record<Platform, number>>>({})

  useEffect(() => {
    const controller = new AbortController()
    fetch('/api/download', { signal: controller.signal })
      .then((response) => response.ok ? response.json() : Promise.reject())
      .then((release: { sizes?: Partial<Record<Platform, number>> }) => setSizes(release.sizes ?? {}))
      .catch(() => { /* Downloads still work if metadata is unavailable. */ })
    return () => controller.abort()
  }, [])

  useEffect(() => {
    document.documentElement.setAttribute('data-theme', 'light')
    // Old invite links now lead to the public downloads and no longer need their token.
    if (/^\/invite\/?$/.test(window.location.pathname)) window.history.replaceState(null, '', '/')
  }, [])

  const downloadFailed = new URLSearchParams(window.location.search).get('error') === 'download'

  return (
    <main className="landing">
      <div className={COL}>
        <header className="pt-12 sm:pt-16">
          <a className="wordmark block text-center no-underline" href="/" aria-label="vibe home">VIBE</a>
          <div className="text-center">
            <h1 className="text-[21px] leading-[1.4] font-medium tracking-[-0.025em] sm:text-[23px]">
              One quiet place to build software.<br />
              <span className="text-muted">Your code, tools and agents, together.</span>
            </h1>
          </div>
        </header>
      </div>

      <figure className="mx-auto mt-9 max-w-[1040px] px-6 sm:px-8">
       <video
            className="block h-auto w-full rounded-[10px] bg-[#111] shadow-[0_30px_60px_-20px_rgba(20,10,0,0.55),0_0_0_1px_rgba(0,0,0,0.25)]"
            src="/test-demo.mp4"
          autoPlay muted loop playsInline preload="metadata"
          width={3344} height={2160}
          aria-label="vibe with a code editor, terminals, git changes, a browser and an agent in one window"
          />
      </figure>

      <div className={COL}>
        <section className="mt-16 space-y-4 sm:mt-20" aria-label="About vibe">
          <p>Building software means a dozen windows: an editor, terminals, a git client, a browser, simulators, and an agent that needs to reach all of them.</p>
          <p className="text-muted">vibe brings them into one quiet window. Write code, run it, review changes and try it in a browser or on a phone, with your agent working alongside you.</p>
          <p className="text-muted">Bring the agent you already use. No account, and nothing passes through our servers.</p>
        </section>

        <section className="mt-20 sm:mt-24" aria-labelledby="inside-heading">
          <h2 id="inside-heading" className="mb-7 font-medium text-ink">What’s inside</h2>
          <ul className="space-y-5">
            {BUILDING.map((feature) => (
              <li key={feature.title}>
                <h3 className="font-medium text-ink">{feature.title}</h3>
                <p className="text-muted">{feature.body}</p>
              </li>
            ))}
          </ul>
        </section>

        <section className="mt-20 sm:mt-24" aria-labelledby="expect-heading">
          <h2 id="expect-heading" className="mb-4 font-medium text-ink">What to expect</h2>
          <p className="text-muted">It’s early: things will change, and some will break. Windows and Linux builds are in beta and may have rough edges.</p>
        </section>

        <section id="downloads" className="mt-20 scroll-mt-8 text-center sm:mt-24" aria-labelledby="download-heading">
          <h2 id="download-heading" className="font-medium wordmark uppercase">Download</h2>
          <div className="mt-6 flex flex-wrap justify-center gap-2" aria-label="Download vibe">
            {DOWNLOADS.map(({ id, name, detail, icon }) => (
              <a key={id} className={`download-button ${id === 'mac-arm' ? 'download-button-primary' : ''}`} href={`/api/download/${id}`}>
                <PlatformIcon name={icon} />
                <span>{name}</span>
                <span className="download-detail">{detail}{sizes[id] ? ` · ${(sizes[id]! / 1e6).toFixed(1)} MB` : ''}</span>
                <span aria-hidden="true">↓</span>
              </a>
            ))}
          </div>
          <p className="mt-4 text-[13px] text-muted">Windows and Linux builds are in beta.</p>
          {downloadFailed && <p role="alert" className="mt-3 text-sm">Downloads are temporarily unavailable. Please try again shortly.</p>}
        </section>

        <footer className="mt-24 border-t border-rule py-8 text-sm text-muted">
          <span>Vibe · @ govi 2026</span>
        </footer>
      </div>
    </main>
  )
}

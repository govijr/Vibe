import { useEffect, useState } from 'react'
import Demo from './demo/Demo'
import Waitlist from './Waitlist'

const REPO = 'https://github.com/govijr/gx'
const BUILD = 'git clone https://github.com/govijr/gx && cd gx && packaging/bundle.sh'

type Theme = 'light' | 'dark' | null

function readTheme(): Theme {
  try {
    const t = localStorage.getItem('gx-site-theme')
    return t === 'light' || t === 'dark' ? t : null
  } catch {
    return null
  }
}

// Shared layout: the narrow reading column, and the muted section heading.
const COL = 'mx-auto max-w-[672px] px-4'
const H2 = 'mb-[18px] font-normal text-muted'

// The words the hero cycles through. The last one stays put as the punchline.
const WORDS = ['editing code.', 'running terminals.', 'reviewing changes.', 'directing agents.', 'testing in a browser.', 'iOS and Android.', 'servers over SSH.', 'everything you build.']

function wordClass(n: number, i: number) {
  if (n === i) return 'text-accent opacity-100'
  if (n < i) return 'text-muted opacity-0'
  return ['', 'text-muted opacity-32', 'text-muted opacity-12', 'text-muted opacity-0'][Math.min(n - i, 3)]
}

function Ticker() {
  const [i, setI] = useState(0)
  useEffect(() => {
    if (matchMedia('(prefers-reduced-motion: reduce)').matches) {
      setI(WORDS.length - 1)
      return
    }
    // Run through the list once and settle on the last word.
    const id = setInterval(
      () =>
        setI((n) => {
          if (n + 1 >= WORDS.length - 1) clearInterval(id)
          return Math.min(n + 1, WORDS.length - 1)
        }),
      1700,
    )
    return () => clearInterval(id)
  }, [])
  return (
    <span className="relative block h-(--line) whitespace-nowrap" aria-live="off">
      <span className="sr-only">{WORDS[WORDS.length - 1]}</span>
      <span
        className="flex flex-col transition-transform duration-700 ease-[cubic-bezier(0.7,0,0.2,1)] motion-reduce:transition-none"
        aria-hidden="true"
        style={{ transform: `translateY(calc(${-i} * var(--line)))` }}
      >
        {WORDS.map((w, n) => (
          <span key={w} className={`block h-(--line) transition-[color,opacity] duration-700 motion-reduce:transition-none ${wordClass(n, i)}`}>
            {w}
          </span>
        ))}
      </span>
    </span>
  )
}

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
        Pick <a href="https://fx.sh">fx</a>, <a href="https://opencode.ai">OpenCode</a>, Claude Code or Codex for each conversation. gx speaks the Agent Client Protocol, so every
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
        Make gx your own, like you would VS Code. Install extensions from the catalog, write your own in a few lines, or ask the agent to{' '}
        <a href={`${REPO}/blob/master/docs/extensions.md`}>build one for you</a>. Every extension works with every agent.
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

export default function App() {
  const [theme, setTheme] = useState<Theme>(readTheme)
  const [copied, setCopied] = useState(false)

  useEffect(() => {
    const root = document.documentElement
    if (theme) root.setAttribute('data-theme', theme)
    else root.removeAttribute('data-theme')
    try {
      if (theme) localStorage.setItem('gx-site-theme', theme)
      else localStorage.removeItem('gx-site-theme')
    } catch {
      /* private mode */
    }
  }, [theme])

  function toggleTheme() {
    setTheme(theme === 'light' ? 'dark' : 'light')
  }

  function copy() {
    navigator.clipboard?.writeText(BUILD).then(() => {
      setCopied(true)
      setTimeout(() => setCopied(false), 1600)
    })
  }

  const navLink = 'no-underline hover:text-ink'

  return (
    <>
      <div className={COL}>
        <nav className="flex items-center justify-between pt-7">
          <a className="flex no-underline" href="/" aria-label="gx home">
            <img className="-ml-1 block [mix-blend-mode:var(--mark-blend)] [filter:var(--mark-filter)]" src="/logo.png" alt="" width={30} height={30} />
          </a>
          <div className="flex items-center gap-[22px] font-mono text-[13px] tracking-[0.04em] text-muted uppercase">
            <a className={navLink} href="#waitlist">
              Waitlist
            </a>
            {/* <a className={`${navLink} max-sm:hidden`} href={REPO}>
              GitHub
            </a> */}
            <button className="cursor-pointer text-[15px] hover:text-ink" onClick={toggleTheme} aria-label="Switch appearance">
              ◐
            </button>
          </div>
        </nav>

        <header className="flex flex-col items-center pt-[14vh]">
          <h1 className="m-0 text-xl leading-(--line) font-medium tracking-[-0.02em] text-balance [--line:1.15em]">
            One tiny, fast, cross-platform app for <Ticker />
          </h1>

          <a
            className="group mt-16 inline-flex max-w-full items-center gap-4 rounded-[18px] border border-rule py-2.5 pr-4 pl-2.5 text-base no-underline transition-colors hover:border-faint hover:bg-well sm:pr-[22px]"
            href="#waitlist"
          >
            <img className="block flex-none rounded-[10px]" src="/icon.png" alt="" width={44} height={44} />
            <span className="flex flex-col flex-wrap gap-x-[34px] sm:flex-row">
              <span>gx is now in public beta.</span>
              <span className="text-accent">
                Join the waitlist <span className="inline-block transition-transform group-hover:translate-x-[3px]">→</span>
              </span>
            </span>
          </a>
        </header>
      </div>

      <br />
      <br />
      <br />
      

      {/* The product video on a grainy gradient card. */}
      <figure className="mx-auto mt-14 max-w-[1040px] px-4 sm:mt-[88px]">
       <video
            className="block h-auto w-full rounded-[10px] bg-[#111] shadow-[0_30px_60px_-20px_rgba(20,10,0,0.55),0_0_0_1px_rgba(0,0,0,0.25)]"
            src="/test-demo.mp4"
            autoPlay
            muted
            loop
            playsInline
            preload="metadata"
            width={3344}
            height={2160}
            aria-label="gx with a code editor, terminals, git changes, a browser and an agent in one window"
          />
      </figure>

      <div className={COL}>
        <section className="mt-16 sm:mt-24 [&_p]:mb-[18px] [&_p]:text-pretty">
          <p>
            Building software means a dozen windows: an editor, a few terminals, a git client, a browser, a simulator or two, and now an agent that needs to reach all of them.
          </p>
          <p>
            gx puts them in one quiet window. Write code, run it, review the changes and try it in a browser or on a phone, on your laptop or a server over SSH, with your agent working right alongside you.
          </p>
          <p>It doesn’t ship a model: bring the agent you already use. No account, and nothing passes through our servers.</p>
        </section>

        <section className="mt-20">
          <h2 className={H2}>What’s inside</h2>
          <ol>
            {BUILDING.map((f, n) => (
              <li key={f.title} className="mb-3.5 flex gap-[18px]">
                <span className="w-[18px] flex-none text-muted tabular-nums">{n + 1}</span>
                <div>
                  <span className="text-ink">{f.title}</span> <span className="text-muted">{f.body}</span>
                </div>
              </li>
            ))}
          </ol>
        </section>

        <section className="mt-20 [&_p]:mb-[18px] [&_p]:text-pretty">
          <h2 className={H2}>What to expect</h2>
          <p>
            It’s early: things will change, and some will break. We’re inviting people from the waitlist in small groups so we can listen properly.
          </p>
          <p>No account needed. Your code stays on your own machines and goes only to the agent you pick.</p>
        </section>
      </div>

      {/* <section className="mx-auto mt-[72px] max-w-[1120px] px-4 sm:mt-[100px]" id="demo">
        <div className="mx-auto max-w-[640px]">
          <h2 className={`${H2} mb-2`}>Try a pretend gx</h2>
          <p className="mb-[22px] text-base text-muted">
            It runs in your browser. Ask it something, press <kbd>⌘K</kbd>, hit <b className="font-medium text-ink">▶ Run</b>, open the panels in the title bar. Scripted agent, nothing
            leaves the page.
          </p>
        </div>
        <Demo siteDark={theme !== 'light'} />
      </section> */}

      <div className={COL}>
        <Waitlist />

        {/* <p className="mt-[72px] text-[15px] text-muted">
          Can’t wait? Build it from source:
          <span className="mt-2.5 flex items-stretch overflow-hidden rounded-[10px] border border-rule bg-well">
            <code className="flex-1 overflow-x-auto rounded-none border-0 bg-transparent px-3.5 py-2.5 text-[12.5px] whitespace-nowrap text-ink [scrollbar-width:none] before:text-muted before:content-['$_']">
              {BUILD}
            </code>
            <button className="min-w-[72px] cursor-pointer border-l border-rule px-3.5 text-[13px] text-muted hover:text-ink" onClick={copy}>
              {copied ? 'Copied' : 'Copy'}
            </button>
          </span>
        </p> */}

        <footer className="mt-[100px] flex items-center gap-[18px] pb-11 font-mono text-xs tracking-[0.03em] [&_a]:no-underline [&_a:hover]:text-accent">
          {/* <a href={`${REPO}/releases`}>Releases</a>
          <span className="h-px flex-1 bg-rule" aria-hidden="true" />
          <a href={REPO}>Source</a>
          <a href={`${REPO}/blob/master/docs/extensions.md`}>Docs</a> */}
        </footer>
      </div>
    </>
  )
}

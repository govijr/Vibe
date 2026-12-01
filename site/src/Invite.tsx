import { useEffect, useState, type ReactNode } from 'react'

// Access is checked by api/invite.ts, which also sends the files. This page has no
// download addresses of its own, so showing it to someone gives them nothing.
type Release = { version: string; sizes?: Record<string, number> }
type State = { access: 'checking' | 'denied' | 'unavailable' } | ({ access: 'granted' } & Release)

// Invite links look like /invite#<token>. Swap the token for a session cookie and
// take it out of the address bar, so it isn't copied or bookmarked by accident.
async function checkAccess(): Promise<State> {
  const token = window.location.hash.slice(1)
  if (token) {
    const res = await fetch('/api/invite/session', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ token }),
    })
    // Keep the token if the server failed, so reloading tries again.
    if (!res.ok && res.status !== 401) return { access: 'unavailable' }
    window.history.replaceState(null, '', window.location.pathname)
    // A bad link falls through: this browser may already have a session.
  }
  const res = await fetch('/api/invite')
  if (res.status === 401) return { access: 'denied' }
  if (!res.ok) return { access: 'unavailable' }
  const { version, sizes } = (await res.json()) as Release
  return { access: 'granted', version, sizes }
}

// React's dev mode runs effects twice; share one check so the token is used once.
let pending: Promise<State> | undefined
const check = () => (pending ??= checkAccess().catch((): State => ({ access: 'unavailable' })).finally(() => (pending = undefined)))

const MESSAGES = {
  checking: { title: 'Checking your invite…', body: '' },
  denied: {
    title: 'You need an invite to download gx.',
    body: 'Open the personal link in your invite email. If it doesn’t work, it may have expired: reply to that email and we’ll help. No invite yet? Join the waitlist.',
  },
  unavailable: { title: 'We can’t load the downloads right now.', body: 'Please reload this page in a few minutes.' },
}

const CARD = 'overflow-hidden rounded-[14px] border border-rule bg-well'
const HEADING = 'm-0 text-[13px] font-normal text-ink/65'
const SOLID = 'inline-flex min-h-10 flex-none items-center justify-center gap-2 rounded-[9px] bg-ink px-4 text-sm font-medium text-paper no-underline transition-opacity hover:opacity-85'

const ICONS = {
  mac: (
    <path
      fill="currentColor"
      d="M12.152 6.896c-.948 0-2.415-1.078-3.96-1.04-2.04.027-3.91 1.183-4.961 3.014-2.117 3.675-.546 9.103 1.519 12.09 1.013 1.454 2.208 3.09 3.792 3.039 1.52-.065 2.09-.987 3.935-.987 1.831 0 2.35.987 3.96.948 1.637-.026 2.676-1.48 3.676-2.948 1.156-1.688 1.636-3.325 1.662-3.415-.039-.013-3.182-1.221-3.22-4.857-.026-3.04 2.48-4.494 2.597-4.559-1.429-2.09-3.623-2.324-4.39-2.376-2-.156-3.675 1.09-4.61 1.09zM15.53 3.83c.843-1.012 1.4-2.427 1.245-3.83-1.207.052-2.662.805-3.532 1.818-.78.896-1.454 2.338-1.273 3.714 1.338.104 2.715-.688 3.559-1.701"
    />
  ),
  windows: <path fill="currentColor" d="M3 3h8.5v8.5H3zM12.5 3H21v8.5h-8.5zM3 12.5h8.5V21H3zM12.5 12.5H21V21h-8.5z" />,
  linux: <path d="m5 7 5 5-5 5M12.5 17H19" />,
  download: <path d="M12 4v11m-4.5-4.5L12 15l4.5-4.5M4.5 16v3.5h15V16" />,
}

function Icon({ name, size = 18 }: { name: keyof typeof ICONS; size?: number }) {
  return (
    <svg className="block flex-none" width={size} height={size} viewBox="0 0 24 24" fill="none" stroke={name === 'linux' || name === 'download' ? 'currentColor' : 'none'} strokeWidth={2} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      {ICONS[name]}
    </svg>
  )
}

function Platform({ icon, title, detail }: { icon: keyof typeof ICONS; title: ReactNode; detail: string }) {
  return (
    <>
      <span className="flex size-10 flex-none items-center justify-center rounded-[9px] border border-rule bg-paper">
        <Icon name={icon} />
      </span>
      <span className="min-w-0 flex-1">
        <span className="block text-[15px] font-medium">{title}</span>
        <span className="block text-[13px] text-ink/65">{detail}</span>
      </span>
    </>
  )
}

export default function Invite({ theme, toggleTheme }: { theme: 'light' | 'dark' | null; toggleTheme: () => void }) {
  const [state, setState] = useState<State>({ access: 'checking' })
  const [failed] = useState(() => new URLSearchParams(window.location.search).get('error') === 'download')

  useEffect(() => {
    let active = true
    const run = () => {
      check().then((next) => {
        if (active) setState(next)
      })
    }
    run()
    // Opening an invite link while already on this page only changes the hash.
    window.addEventListener('hashchange', run)
    return () => {
      active = false
      window.removeEventListener('hashchange', run)
    }
  }, [])

  const size = (platform: string) => {
    const bytes = state.access === 'granted' ? state.sizes?.[platform] : undefined
    return bytes ? ` · ${(bytes / 1e6).toFixed(1)} MB` : ''
  }

  const row = (platform: string, icon: keyof typeof ICONS, title: string, detail: string) => (
    <li>
      <a className="group flex items-center gap-3 rounded-[10px] p-2 no-underline transition-[background-color] hover:bg-paper" href={`/api/invite/download/${platform}`}>
        <Platform icon={icon} title={<><span className="sr-only">Download gx for </span>{title}</>} detail={detail + size(platform)} />
        <span className="pr-2 text-ink/65 transition-colors group-hover:text-accent">
          <Icon name="download" />
        </span>
      </a>
    </li>
  )

  const granted = state.access === 'granted'

  return (
    <main className="relative mx-auto flex min-h-screen max-w-[592px] flex-col items-center px-4 pt-[12vh] pb-12">
      <button className="absolute top-5 right-4 flex size-10 items-center justify-center font-mono text-[15px] text-muted hover:text-ink" onClick={toggleTheme} aria-label={`Switch to ${theme === 'light' ? 'dark' : 'light'} appearance`}>
        ◐
      </button>

      <header className="flex max-w-[440px] flex-col items-center text-center" aria-live="polite">
        {/* The logo's background is just off white; brighten it so its edges don't show. */}
        <a className="flex no-underline [mix-blend-mode:var(--mark-blend)] [filter:var(--mark-filter)]" href="/" aria-label="gx home">
          <img className="block brightness-105" src="/logo.png" alt="" width={48} height={48} />
        </a>
        <h1 className="mt-6 text-[32px] leading-tight font-medium tracking-[-0.04em] text-balance sm:text-[40px]">{granted ? 'You’re in. Get gx.' : MESSAGES[state.access].title}</h1>
        <p className="mt-4 text-base text-pretty text-ink/65">
          {granted ? 'Download it, open a project and bring the coding agent you already use. No gx account needed.' : MESSAGES[state.access].body}
        </p>
        {state.access === 'denied' && (
          <a className={`${SOLID} mt-8`} href="/#waitlist">
            Join the waitlist
          </a>
        )}
      </header>

      {state.access === 'granted' && (
        <>
          {failed && (
            <p className="mt-6 text-center text-sm text-accent" role="alert">
              That download didn’t start. Please try again in a few minutes.
            </p>
          )}

          <section className={`${CARD} mt-10 w-full`} aria-label="Download gx for Mac">
            <div className="flex flex-wrap items-center gap-3 p-4">
              <Platform icon="mac" title="gx for Mac" detail={`Version ${state.version} · Apple silicon${size('mac-arm')}`} />
              <a className={`${SOLID} max-[430px]:w-full`} href="/api/invite/download/mac-arm" aria-label="Download gx for Mac with Apple silicon">
                Download <Icon name="download" size={16} />
              </a>
            </div>
            <div className="border-t border-rule p-2">
              <h2 className={`${HEADING} px-2 pt-2 pb-1`}>Older Macs</h2>
              <ul>{row('mac-intel', 'mac', 'Mac with Intel', `Version ${state.version}`)}</ul>
            </div>
          </section>

          <section className={`${CARD} mt-2 w-full p-2`} aria-labelledby="beta">
            <div className="px-2 pt-2 pb-3">
              <h2 className={`${HEADING} flex items-center gap-2`} id="beta">
                Windows and Linux <span className="rounded-full border border-accent/50 px-2 py-px text-xs text-accent">Beta</span>
              </h2>
              <p className="mt-2 text-sm text-pretty">
                gx hasn’t been tested on Windows or Linux yet, so expect errors, and some things may not work at all.
              </p>
            </div>
            <ul>
              {row('windows', 'windows', 'Windows', `Version ${state.version} · Windows 10 or newer, x64`)}
              {row('appimage', 'linux', 'Linux AppImage', `Version ${state.version} · x64`)}
              {row('deb', 'linux', 'Debian and Ubuntu', `Version ${state.version} · x64 .deb`)}
            </ul>
          </section>
        </>
      )}

      <footer className="mt-8 max-w-[440px] text-center text-sm text-pretty text-ink/65">
        {granted ? 'Found a bug or need help? Reply to your invite email. Your invite link is personal, so please don’t share it.' : 'Need help? Reply to your gx invite email.'}
      </footer>
    </main>
  )
}

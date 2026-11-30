import { useEffect, useState } from 'react'

// Access is checked by api/invite.ts, which also sends the files. This page has no
// download addresses of its own, so showing it to someone gives them nothing.
type State = { access: 'checking' | 'denied' | 'unavailable' } | { access: 'granted'; version: string }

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
  const { version } = (await res.json()) as { version: string }
  return { access: 'granted', version }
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

const BUTTON = 'inline-flex min-h-11 items-center justify-center rounded-[9px] border border-rule bg-well px-4 py-2 text-sm text-ink no-underline transition-colors hover:border-faint hover:bg-paper'
const PLATFORM = 'rounded-[12px] border border-rule p-5 sm:p-6'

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

  const link = (platform: string, label: string) => (
    <a className={BUTTON} href={`/api/invite/download/${platform}`}>
      {label} <span className="ml-2 text-muted" aria-hidden="true">↓</span>
    </a>
  )

  return (
    <main className="mx-auto min-h-screen max-w-[760px] px-5 pb-16">
      <nav className="flex items-center justify-between pt-7">
        <a className="flex no-underline" href="/" aria-label="gx home">
          <img className="-ml-1 block [mix-blend-mode:var(--mark-blend)] [filter:var(--mark-filter)]" src="/logo.png" alt="gx" width={30} height={30} />
        </a>
        <button className="font-mono text-[13px] text-muted hover:text-ink" onClick={toggleTheme} aria-label={`Switch to ${theme === 'light' ? 'dark' : 'light'} appearance`}>
          ◐
        </button>
      </nav>

      {state.access === 'granted' ? (
        <>
          <header className="mt-24 max-w-[620px]">
            <p className="font-mono text-xs tracking-[0.08em] text-accent uppercase">You’re invited</p>
            <h1 className="mt-3 text-[34px] leading-tight font-medium tracking-[-0.04em] text-balance sm:text-[46px]">Meet gx on your own machine.</h1>
            <p className="mt-5 max-w-[560px] text-muted">
              Download gx for your platform and start building with the coding agent you already use. Your code stays on your machine and goes only to the agent you choose.
            </p>
            <p className="mt-5 font-mono text-xs text-faint">gx {state.version}</p>
            {failed && (
              <p className="mt-5 text-sm text-accent" role="alert">
                That download didn’t start. Please try again in a few minutes.
              </p>
            )}
          </header>

          <section className="mt-10 grid gap-3 sm:grid-cols-2" aria-label="Download gx">
            <article className={PLATFORM}>
              <h2 className="m-0 text-lg font-medium">macOS</h2>
              <p className="mt-1 text-sm text-muted">Choose the build for your Mac.</p>
              <div className="mt-5 flex flex-wrap gap-2">
                {link('mac-arm', 'Apple silicon')}
                {link('mac-intel', 'Intel')}
              </div>
            </article>
            <article className={PLATFORM}>
              <h2 className="m-0 text-lg font-medium">Windows</h2>
              <p className="mt-1 text-sm text-muted">Windows 10 or newer, x64.</p>
              <div className="mt-5 flex flex-wrap gap-2">{link('windows', 'Download for Windows')}</div>
            </article>
            <article className={`${PLATFORM} sm:col-span-2`}>
              <h2 className="m-0 text-lg font-medium">Linux</h2>
              <p className="mt-1 text-sm text-muted">For x64 systems.</p>
              <div className="mt-5 flex flex-wrap gap-2">
                {link('appimage', 'AppImage')}
                {link('deb', 'Debian / Ubuntu (.deb)')}
              </div>
            </article>
          </section>
          <p className="mt-6 text-sm text-muted">Your invite link is personal, so please don’t share it.</p>
        </>
      ) : (
        <header className="mt-24 max-w-[620px]" aria-live="polite">
          <p className="font-mono text-xs tracking-[0.08em] text-accent uppercase">Invite only</p>
          <h1 className="mt-3 text-[34px] leading-tight font-medium tracking-[-0.04em] text-balance sm:text-[46px]">{MESSAGES[state.access].title}</h1>
          <p className="mt-5 max-w-[560px] text-muted">{MESSAGES[state.access].body}</p>
          {state.access === 'denied' && (
            <a className={`${BUTTON} mt-8`} href="/#waitlist">
              Join the waitlist
            </a>
          )}
        </header>
      )}

      <footer className="mt-20 border-t border-rule pt-5 text-sm text-muted">
        Questions or trouble installing? Reply to your gx invite email and we’ll help.
      </footer>
    </main>
  )
}

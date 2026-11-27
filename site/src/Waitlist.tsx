import { useState, type FormEvent } from 'react'

// Sign-ups go to our own endpoint (api/waitlist.ts), which emails them to the
// waitlist inbox through AgentMail. The API key stays on the server.
const ENDPOINT = '/api/waitlist'

type State = 'idle' | 'sending' | 'done' | 'error'

const EMAIL = /^[^\s@]+@[^\s@]+\.[^\s@]+$/

function browserHints() {
  try {
    return { timezone: Intl.DateTimeFormat().resolvedOptions().timeZone, language: navigator.language }
  } catch {
    return {}
  }
}

export default function Waitlist() {
  const [email, setEmail] = useState('')
  const [twitter, setTwitter] = useState('')
  const [linkedin, setLinkedin] = useState('')
  const [trap, setTrap] = useState('')
  const [more, setMore] = useState(false)
  const [state, setState] = useState<State>('idle')
  const [msg, setMsg] = useState('')

  async function submit(e: FormEvent) {
    e.preventDefault()
    if (state === 'sending' || state === 'done') return
    if (!EMAIL.test(email.trim())) {
      setState('error')
      setMsg('That doesn’t look like an email address.')
      return
    }
    if (trap) {
      // Bots fill the hidden field; pretend it worked.
      setState('done')
      return
    }
    setState('sending')
    setMsg('')
    try {
      const res = await fetch(ENDPOINT, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Accept: 'application/json' },
        body: JSON.stringify({ email: email.trim(), twitter: twitter.trim(), linkedin: linkedin.trim(), website: trap, ...browserHints() }),
      })
      if (!res.ok) throw new Error(String(res.status))
      setState('done')
      setMsg('You’re on the list. We’ll be in touch.')
    } catch {
      setState('error')
      setMsg('Something went wrong. Please try again in a moment.')
    }
  }

  const ready = EMAIL.test(email.trim())
  const locked = state === 'sending' || state === 'done'

  const fieldRow = 'border-b border-rule transition-colors duration-300 hover:border-faint focus-within:border-faint'
  const bare = 'min-w-0 appearance-none rounded-none border-0 bg-transparent p-0 text-ink outline-none placeholder:text-faint disabled:text-muted'
  const button = [
    'flex flex-none transition-[opacity,transform] duration-200 [&_svg]:size-[1.2em]',
    state === 'done' ? 'text-accent opacity-100 animate-[pop_0.35s_cubic-bezier(0.3,1.6,0.5,1)]' : 'text-ink',
    state === 'sending' ? 'animate-[pulse-soft_0.9s_ease-in-out_infinite]' : '',
    state !== 'done' && !ready ? 'opacity-30' : '',
    ready && !locked ? 'cursor-pointer hover:-translate-x-0.5' : 'cursor-default',
  ].join(' ')

  return (
    <section className="mt-[110px] scroll-mt-20" id="waitlist">
      <h2 className="m-0 font-normal text-ink">Sign up to secure your place in the waitlist</h2>
      <form className="relative" onSubmit={submit} noValidate>
        <div className={`relative mt-[30px] flex w-full max-w-[460px] items-center gap-6 pb-3 ${fieldRow} ${state === 'error' ? 'border-accent hover:border-accent' : ''}`}>
          <label className="sr-only" htmlFor="waitlist-email">
            Email address
          </label>
          <input
            id="waitlist-email"
            className={`flex-1 ${bare}`}
            type="email"
            name="email"
            autoComplete="email"
            spellCheck={false}
            placeholder="you@example.com"
            value={email}
            disabled={state === 'done'}
            aria-describedby="waitlist-hint waitlist-msg"
            onChange={(e) => {
              setEmail(e.target.value)
              if (state === 'error') setState('idle')
            }}
          />
          <span id="waitlist-hint" className="sr-only">
            Press return or select the arrow to sign up.
          </span>
          <input
            className="pointer-events-none absolute size-0 opacity-0"
            type="text"
            name="website"
            tabIndex={-1}
            aria-hidden="true"
            autoComplete="off"
            value={trap}
            onChange={(e) => setTrap(e.target.value)}
          />
          <button type="submit" aria-label="Sign up" className={button} disabled={locked}>
            {state === 'done' ? (
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                <path d="M22 12a10 10 0 1 0-20 0 10 10 0 0 0 20 0Z" />
                <path d="M8 12.5 10.5 15 16 9" />
              </svg>
            ) : (
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                <path d="M11 6h4.5a4.5 4.5 0 1 1 0 9H4" />
                <path d="M7 12s-3 2.2-3 3 3 3 3 3" />
              </svg>
            )}
          </button>
        </div>

        <button
          type="button"
          className="group mt-5 flex items-center gap-1.5 font-mono text-[11px] tracking-[0.06em] text-muted uppercase hover:text-ink"
          aria-expanded={more}
          aria-controls="waitlist-optional"
          onClick={() => setMore((m) => !m)}
        >
          <svg
            className={`size-2.5 transition-transform duration-200 motion-reduce:transition-none ${more ? 'rotate-90' : ''}`}
            viewBox="0 0 10 10"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.4"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="M3.5 2 6.5 5l-3 3" />
          </svg>
          Optional
          <span className="text-faint normal-case tracking-normal">· X, LinkedIn</span>
        </button>

        {/* Collapsed with a grid-rows transition; `invisible` takes the fields out of the tab order while closed. */}
        <div
          id="waitlist-optional"
          className={`grid transition-[grid-template-rows,visibility] duration-300 ease-out motion-reduce:transition-none ${more ? 'visible grid-rows-[1fr]' : 'invisible grid-rows-[0fr]'}`}
        >
        <div className="min-h-0 overflow-hidden">
        <div className="mt-4 flex w-full max-w-[460px] flex-col gap-[22px] pb-px sm:flex-row sm:gap-7">
          {[
            { label: 'X / Twitter', name: 'twitter', placeholder: '@handle', max: 100, value: twitter, set: setTwitter },
            { label: 'LinkedIn', name: 'linkedin', placeholder: 'linkedin.com/in/you', max: 200, value: linkedin, set: setLinkedin },
          ].map((f) => (
            <label key={f.name} className={`flex min-w-0 flex-1 flex-col gap-1.5 pb-2 ${fieldRow}`}>
              <span className="font-mono text-[11px] tracking-[0.06em] text-muted uppercase">{f.label}</span>
              <input
                className={`text-base ${bare}`}
                type="text"
                name={f.name}
                autoComplete="off"
                spellCheck={false}
                placeholder={f.placeholder}
                maxLength={f.max}
                value={f.value}
                disabled={state === 'done'}
                onChange={(e) => f.set(e.target.value)}
              />
            </label>
          ))}
        </div>
        </div>
        </div>
        <span id="waitlist-msg" role="status" aria-live="polite" className={`pointer-events-none absolute top-full left-0 mt-2.5 bg-ink px-[11px] py-1.5 text-[15px] text-paper transition-[opacity,transform] duration-200 ${msg ? 'translate-y-0 opacity-100' : '-translate-y-1 opacity-0'}`}>
          {msg}
        </span>
      </form>
      <p className="mt-[58px] max-w-[440px] text-base text-muted">
        We’ll email you when your invite is ready, and about releases along the way. Nothing else. Socials just help us say hello, and we note your rough location to plan
        invites.
      </p>
    </section>
  )
}

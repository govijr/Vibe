// POST /api/waitlist  { email, twitter?, linkedin?, timezone?, language?, website? }
//
// Emails each sign-up to the gx waitlist inbox through AgentMail, so they can be
// reviewed by hand. Runs on the server only: AGENTMAIL_API_KEY must never reach
// the browser bundle.
//
// Written against the Web Fetch API (Request -> Response): worker/index.ts serves
// it on Cloudflare, and vite.config.ts mounts it for `npm run dev`.

const INBOX = 'wanderinglawyer883@agentmail.to'
const API = 'https://api.agentmail.to/v0'
const EMAIL = /^[^\s@]+@[^\s@]+\.[^\s@]+$/

function json(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
}

// One line of untrusted text: no control characters or newlines, capped.
function clean(v: unknown, max = 120): string {
  return typeof v === 'string' ? v.replace(/[\u0000-\u001f\u007f]+/g, ' ').trim().slice(0, max) : ''
}

// "@name", "name", "x.com/name", "https://twitter.com/name?s=1" -> https://x.com/name
function twitterLine(raw: string): string {
  if (!raw) return ''
  const m = raw.match(/^(?:https?:\/\/)?(?:www\.|mobile\.)?(?:twitter|x)\.com\/@?([A-Za-z0-9_]{1,15})\b/i) ?? raw.match(/^@?([A-Za-z0-9_]{1,15})$/)
  return m ? `@${m[1]}  https://x.com/${m[1]}` : `${raw}  (as typed)`
}

// "name", "linkedin.com/in/name", "https://www.linkedin.com/in/name/" -> https://www.linkedin.com/in/name
function linkedinLine(raw: string): string {
  if (!raw) return ''
  const m = raw.match(/^(?:https?:\/\/)?(?:[a-z]{2,3}\.)?linkedin\.com\/(in|company)\/([A-Za-z0-9\-_%.]{2,100})\/?/i)
  if (m) return `https://www.linkedin.com/${m[1].toLowerCase()}/${m[2]}`
  if (/^[A-Za-z0-9\-_]{3,100}$/.test(raw)) return `https://www.linkedin.com/in/${raw}`
  return `${raw}  (as typed)`
}

// Location the host already knows for the request. On Cloudflare the Worker
// passes request.cf in; elsewhere we fall back to the host's geo headers.
export type Geo = { city?: string; region?: string; country?: string; timezone?: string }

// Rough location from the host (Cloudflare, Vercel, Netlify) and what the
// browser told us. No IP lookups against third parties.
function locationLines(req: Request, body: Record<string, unknown>, geo: Geo = {}): string[] {
  const h = (name: string) => {
    const v = req.headers.get(name)
    if (!v) return ''
    try {
      return clean(decodeURIComponent(v), 80)
    } catch {
      return clean(v, 80)
    }
  }
  let netlify: { city?: string; country?: { code?: string }; subdivision?: { name?: string } } = {}
  try {
    const raw = req.headers.get('x-nf-geo')
    if (raw) netlify = JSON.parse(new TextDecoder().decode(Uint8Array.from(atob(raw), (c) => c.charCodeAt(0))))
  } catch {
    /* ignore */
  }
  const city = clean(geo.city, 80) || h('x-vercel-ip-city') || h('cf-ipcity') || clean(netlify.city, 80)
  const region = clean(geo.region, 80) || h('x-vercel-ip-country-region') || h('cf-region') || clean(netlify.subdivision?.name, 80)
  const country = clean(geo.country, 8) || h('x-vercel-ip-country') || h('cf-ipcountry') || clean(netlify.country?.code, 8)
  const ipTz = clean(geo.timezone, 60) || h('x-vercel-ip-timezone') || h('cf-timezone')
  const tz = clean(body.timezone, 60)
  const lang = clean(body.language, 35)
  const acceptLang = clean(req.headers.get('accept-language') ?? '', 80)

  const place = [city, region, country].filter(Boolean).join(', ')
  return [
    `IP location:      ${place || 'unknown (host sent no geo headers)'}`,
    ipTz && `IP timezone:      ${ipTz}`,
    `Browser timezone: ${tz || 'unknown'}`,
    `Browser language: ${lang || 'unknown'}${acceptLang ? `  (Accept-Language: ${acceptLang})` : ''}`,
  ].filter(Boolean) as string[]
}

// `process` doesn't exist on Cloudflare Workers, so only read it where it does.
const envKey = () => (typeof process !== 'undefined' ? process.env.AGENTMAIL_API_KEY : undefined)

export async function handleWaitlist(req: Request, apiKey = envKey(), geo?: Geo): Promise<Response> {
  if (req.method !== 'POST') return json(405, { error: 'method not allowed' })

  let body: Record<string, unknown>
  try {
    body = await req.json()
    if (!body || typeof body !== 'object') throw new Error()
  } catch {
    return json(400, { error: 'bad json' })
  }

  const email = clean(body.email, 254)
  if (!email || !EMAIL.test(email)) return json(400, { error: 'invalid email' })
  // Honeypot: bots fill the hidden "website" field. Say yes, send nothing.
  if (clean(body.website)) return json(200, { ok: true })

  if (!apiKey) {
    console.error('[waitlist] AGENTMAIL_API_KEY is not set')
    return json(500, { error: 'not configured' })
  }

  const twitter = twitterLine(clean(body.twitter, 100))
  const linkedin = linkedinLine(clean(body.linkedin, 200))
  const text = [
    'New gx waitlist sign-up.',
    '',
    `Email:     ${email}`,
    `X:         ${twitter || '-'}`,
    `LinkedIn:  ${linkedin || '-'}`,
    '',
    'Location hints (approximate):',
    ...locationLines(req, body, geo),
    '',
    `When: ${new Date().toISOString()}`,
    '',
    'Reply to this message to write to them directly.',
  ].join('\n')

  const res = await fetch(`${API}/inboxes/${encodeURIComponent(INBOX)}/messages/send`, {
    method: 'POST',
    headers: { Authorization: `Bearer ${apiKey}`, 'Content-Type': 'application/json' },
    body: JSON.stringify({
      to: [INBOX],
      reply_to: email,
      subject: `gx waitlist: ${email}`,
      text,
      labels: ['waitlist'],
    }),
  })

  if (!res.ok) {
    console.error('[waitlist] AgentMail send failed', res.status, (await res.text()).slice(0, 500))
    return json(502, { error: 'send failed' })
  }
  return json(200, { ok: true })
}


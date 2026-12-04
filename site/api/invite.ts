// Waitlist-only downloads. Each invite link holds a signed token
// (scripts/make_invites.py makes them), so no email addresses are stored here.
//
//   POST /api/invite/session { token }   checks an invite, sets a session cookie
//   GET  /api/invite                     the current version and file sizes (needs the cookie)
//   GET  /api/invite/download/<platform> the installer itself (needs the cookie)
//
// Tokens and sessions look like "<id>.<expiry>.<signature>". The id is derived
// from the email address with INVITE_SECRET, so it doesn't reveal the address.
// Anything missing or wrong means no access.
//
// Like api/waitlist.ts: served by worker/index.ts, and by vite.config.ts in dev.

const RELEASES = 'https://github.com/govijr/agent-phone-v2/releases'
const COOKIE = '__Host-gx-invite'
const SESSION_SECONDS = 30 * 24 * 60 * 60
const VERSION_CACHE_MS = 5 * 60 * 1000

// The names the release workflow gives each installer.
const FILES: Record<string, (version: string) => string> = {
  'mac-arm': (v) => `gx-${v}-macos-arm64.dmg`,
  'mac-intel': (v) => `gx-${v}-macos-x64.dmg`,
  windows: () => 'gx-win-x64-Setup.exe',
  appimage: () => 'gx-linux-x64.AppImage',
  deb: (v) => `gx-${v}-linux-x64.deb`,
}

// INVITE_SECRET signs invites; changing it cancels every invite and session.
// INVITE_BLOCKED is an optional comma-separated list of ids to turn away.
export type InviteConfig = { secret?: string; blocked?: string }
type Kind = 'invite' | 'session'
type Grant = { id: string; expires: number }

const NO_STORE = { 'Cache-Control': 'private, no-store' }

function json(status: number, body: unknown, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json', ...NO_STORE, ...headers } })
}

function redirect(location: string): Response {
  return new Response(null, { status: 302, headers: { Location: location, ...NO_STORE } })
}

const now = () => Math.floor(Date.now() / 1000)

function signingKey(secret: string): Promise<CryptoKey> {
  return crypto.subtle.importKey('raw', new TextEncoder().encode(secret), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign', 'verify'])
}

// The kind is signed too, so an invite can't be used as a session or the reverse.
const signed = (kind: Kind, id: string, expires: number) => new TextEncoder().encode(`gx-${kind}-v1.${id}.${expires}`)

function toBase64Url(bytes: ArrayBuffer): string {
  return btoa(String.fromCharCode(...new Uint8Array(bytes))).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')
}

function fromBase64Url(text: string) {
  return Uint8Array.from(atob(text.replace(/-/g, '+').replace(/_/g, '/')), (c) => c.charCodeAt(0))
}

async function verify(kind: Kind, token: unknown, secret: string, blocked: Set<string>): Promise<Grant | null> {
  const parts = typeof token === 'string' ? token.match(/^([A-Za-z0-9_-]{16})\.([1-9]\d{9})\.([A-Za-z0-9_-]{43})$/) : null
  if (!parts) return null
  const id = parts[1]
  const expires = Number(parts[2])
  // crypto.subtle.verify compares in constant time.
  const valid = await crypto.subtle.verify('HMAC', await signingKey(secret), fromBase64Url(parts[3]), signed(kind, id, expires))
  return valid && expires > now() && !blocked.has(id) ? { id, expires } : null
}

function sessionCookie(req: Request): string | undefined {
  for (const part of (req.headers.get('cookie') ?? '').split(';')) {
    const [name, ...value] = part.trim().split('=')
    if (name === COOKIE) return value.join('=')
  }
}

// GitHub's API limits requests per IP address, and Workers share theirs, so read
// the version from where /releases/latest redirects instead.
let latest: { version: string; at: number } | undefined

async function latestVersion(): Promise<string> {
  if (latest && Date.now() - latest.at < VERSION_CACHE_MS) return latest.version
  const res = await fetch(`${RELEASES}/latest`, { redirect: 'manual' })
  const version = res.headers.get('location')?.match(/\/releases\/tag\/v(\d+\.\d+\.\d+)$/)?.[1]
  if (!version) throw new Error(`no release version (GitHub returned ${res.status})`)
  latest = { version, at: Date.now() }
  return version
}

// Sizes are a nicety: leave out any that can't be read quickly, and try again
// next time. The page works without them.
let sizes: { version: string; bytes: Record<string, number> } | undefined

async function fileSizes(version: string): Promise<Record<string, number>> {
  if (sizes?.version === version) return sizes.bytes
  const bytes: Record<string, number> = {}
  await Promise.all(
    Object.entries(FILES).map(async ([platform, name]) => {
      try {
        const res = await fetch(`${RELEASES}/download/v${version}/${name(version)}`, { method: 'HEAD', signal: AbortSignal.timeout(2500) })
        const length = Number(res.headers.get('content-length'))
        if (res.ok && length > 0) bytes[platform] = length
      } catch (error) {
        console.error(`[invite] no size for ${platform}`, error)
      }
    }),
  )
  if (Object.keys(bytes).length === Object.keys(FILES).length) sizes = { version, bytes }
  return bytes
}

async function startSession(req: Request, secret: string, blocked: Set<string>): Promise<Response> {
  let token: unknown
  try {
    token = ((await req.json()) as { token?: unknown } | null)?.token
  } catch {
    return json(400, { error: 'bad json' })
  }
  const invite = await verify('invite', token, secret, blocked)
  if (!invite) return json(401, { error: 'invalid invite' })

  // A session never outlasts the invite it came from.
  const expires = Math.min(invite.expires, now() + SESSION_SECONDS)
  const signature = toBase64Url(await crypto.subtle.sign('HMAC', await signingKey(secret), signed('session', invite.id, expires)))
  const cookie = `${COOKIE}=${invite.id}.${expires}.${signature}; Path=/; Max-Age=${expires - now()}; HttpOnly; Secure; SameSite=Strict`
  return json(200, { ok: true }, { 'Set-Cookie': cookie })
}

// Sends the file through this server, so visitors never get its public address.
async function download(req: Request, platform: string): Promise<Response> {
  try {
    const version = await latestVersion()
    const name = FILES[platform](version)
    const range = req.headers.get('range')
    const file = await fetch(`${RELEASES}/download/v${version}/${name}`, { headers: range ? { Range: range } : {} })
    if (!file.ok && file.status !== 416) throw new Error(`${name}: GitHub returned ${file.status}`)
    const headers = new Headers({
      'Content-Type': 'application/octet-stream',
      'Content-Disposition': `attachment; filename="${name}"`,
      'X-Content-Type-Options': 'nosniff',
      ...NO_STORE,
    })
    for (const header of ['content-length', 'content-range', 'accept-ranges', 'etag']) {
      const value = file.headers.get(header)
      if (value) headers.set(header, value)
    }
    return new Response(file.body, { status: file.status, headers })
  } catch (error) {
    console.error('[invite] download failed', error)
    // Browsers open downloads as pages, so go back to one that explains.
    return redirect('/invite?error=download')
  }
}

// Public downloads follow the current stable release without requiring a session.
export async function handlePublicDownload(req: Request): Promise<Response> {
  const { pathname } = new URL(req.url)
  if (pathname === '/api/download') {
    if (req.method !== 'GET') return json(405, { error: 'method not allowed' })
    try {
      const version = await latestVersion()
      return json(200, { version, sizes: await fileSizes(version) })
    } catch (error) {
      console.error('[download] release metadata unavailable', error)
      return json(502, { error: 'downloads unavailable' })
    }
  }
  const platform = pathname.match(/^\/api\/download\/([a-z-]+)$/)?.[1]
  if (!platform || !Object.hasOwn(FILES, platform)) return json(404, { error: 'not found' })
  if (req.method !== 'GET') return json(405, { error: 'method not allowed' })
  try {
    const version = await latestVersion()
    return redirect(`${RELEASES}/download/v${version}/${FILES[platform](version)}`)
  } catch (error) {
    console.error('[download] version check failed', error)
    return redirect('/?error=download#downloads')
  }
}

export async function handleInvite(req: Request, config: InviteConfig): Promise<Response> {
  const { pathname } = new URL(req.url)
  const secret = config.secret?.trim() ?? ''
  if (secret.length < 32) {
    console.error('[invite] INVITE_SECRET is missing or shorter than 32 characters')
    return json(503, { error: 'not configured' })
  }
  const blocked = new Set((config.blocked ?? '').split(',').map((id) => id.trim()).filter(Boolean))

  if (pathname === '/api/invite/session') {
    return req.method === 'POST' ? startSession(req, secret, blocked) : json(405, { error: 'method not allowed' })
  }

  const platform = pathname.match(/^\/api\/invite\/download\/([a-z-]+)$/)?.[1]
  const known = platform !== undefined && Object.hasOwn(FILES, platform)
  if (pathname !== '/api/invite' && !known) return json(404, { error: 'not found' })
  if (req.method !== 'GET') return json(405, { error: 'method not allowed' })

  const session = await verify('session', sessionCookie(req), secret, blocked)
  if (known) return session ? download(req, platform) : redirect('/invite')
  if (!session) return json(401, { error: 'invite needed' })
  try {
    const version = await latestVersion()
    return json(200, { version, sizes: await fileSizes(version) })
  } catch (error) {
    console.error('[invite] version check failed', error)
    return json(502, { error: 'downloads unavailable' })
  }
}

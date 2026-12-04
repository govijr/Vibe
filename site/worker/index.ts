// Cloudflare Worker for the gx site: serves the built site from dist/ and
// handles the waitlist and invite APIs. wrangler.jsonc routes /api/* here first; every
// other path goes straight to the static assets.
import { handleInvite, handlePublicDownload } from '../api/invite'
import { handleWaitlist } from '../api/waitlist'

interface Env {
  ASSETS: { fetch: (req: Request) => Promise<Response> }
  AGENTMAIL_API_KEY?: string // set with `wrangler secret put AGENTMAIL_API_KEY`
  INVITE_SECRET?: string // signs invites; also set with `wrangler secret put`
  INVITE_BLOCKED?: string // optional ids to turn away, comma-separated; same command
}

type Cf = { city?: string; region?: string; country?: string; timezone?: string }

export default {
  async fetch(req: Request, env: Env): Promise<Response> {
    const { pathname } = new URL(req.url)
    if (pathname === '/api/waitlist') {
      const cf = ((req as Request & { cf?: Cf }).cf ?? {}) as Cf
      return handleWaitlist(req, env.AGENTMAIL_API_KEY, { city: cf.city, region: cf.region, country: cf.country, timezone: cf.timezone })
    }
    if (pathname === '/api/download' || pathname.startsWith('/api/download/')) return handlePublicDownload(req)
    if (pathname === '/api/invite' || pathname.startsWith('/api/invite/')) {
      return handleInvite(req, { secret: env.INVITE_SECRET, blocked: env.INVITE_BLOCKED })
    }
    if (pathname.startsWith('/api/')) return new Response('Not found', { status: 404 })
    return env.ASSETS.fetch(req)
  },
}

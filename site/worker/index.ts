// Cloudflare Worker for the gx site: serves the built site from dist/ and
// handles the waitlist API. wrangler.jsonc routes /api/* here first; every
// other path goes straight to the static assets.
import { handleWaitlist } from '../api/waitlist'

interface Env {
  ASSETS: { fetch: (req: Request) => Promise<Response> }
  AGENTMAIL_API_KEY?: string // set with `wrangler secret put AGENTMAIL_API_KEY`
}

type Cf = { city?: string; region?: string; country?: string; timezone?: string }

export default {
  async fetch(req: Request, env: Env): Promise<Response> {
    const { pathname } = new URL(req.url)
    if (pathname === '/api/waitlist') {
      const cf = ((req as Request & { cf?: Cf }).cf ?? {}) as Cf
      return handleWaitlist(req, env.AGENTMAIL_API_KEY, { city: cf.city, region: cf.region, country: cf.country, timezone: cf.timezone })
    }
    if (pathname.startsWith('/api/')) return new Response('Not found', { status: 404 })
    return env.ASSETS.fetch(req)
  },
}

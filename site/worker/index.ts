// Cloudflare Worker for the gx site: serves the built site from dist/ and
// handles APIs and makes social image URLs absolute for the serving domain.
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
    const response = await env.ASSETS.fetch(req)
    if (!response.headers.get('content-type')?.includes('text/html')) return response
    const origin = new URL(req.url).origin
    return new HTMLRewriter()
      .on('meta[property="og:image"], meta[name="twitter:image"]', {
        element(element) { element.setAttribute('content', `${origin}/og-image.png`) },
      })
      .on('meta[property="og:url"]', {
        element(element) { element.setAttribute('content', `${origin}/`) },
      })
      .transform(response)
  },
}

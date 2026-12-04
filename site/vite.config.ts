import { defineConfig, loadEnv, type Plugin } from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'
import { handleInvite, handlePublicDownload } from './api/invite'
import { handleWaitlist } from './api/waitlist'

type Handler = (req: Request) => Promise<Response>

// Serves the api/ handlers during `npm run dev` / `vite preview`, as
// worker/index.ts does in production. Secrets come from the shell or site/.env
// (no VITE_ prefix, so they never enter the bundle).
function siteApi(routes: Record<string, Handler>): Plugin {
  // Block body on purpose: a function returned from configureServer is treated as a post-hook.
  const mount = (server: { middlewares: { use: (path: string, fn: (req: any, res: any) => void) => void } }): void => {
    for (const [path, handle] of Object.entries(routes)) {
      server.middlewares.use(path, async (req, res) => {
        const chunks: Buffer[] = []
        for await (const c of req) chunks.push(c as Buffer)
        // originalUrl keeps the route's own path, which req.url leaves out.
        const request = new Request(`http://localhost${req.originalUrl ?? ''}`, {
          method: req.method,
          headers: Object.entries(req.headers as Record<string, string | string[] | undefined>).flatMap(([k, v]) =>
            v === undefined ? [] : (Array.isArray(v) ? v : [v]).map((x) => [k, x] as [string, string]),
          ),
          body: req.method === 'POST' ? Buffer.concat(chunks) : undefined,
        })
        const response = await handle(request)
        res.statusCode = response.status
        response.headers.forEach((value, name) => res.setHeader(name, value))
        res.end(Buffer.from(await response.arrayBuffer()))
      })
    }
  }
  return { name: 'site-api', configureServer: mount, configurePreviewServer: mount }
}

export default defineConfig(({ mode }) => {
  const env = loadEnv(mode, process.cwd(), '')
  // loadEnv prefers the shell's values over site/.env.
  const api = siteApi({
    '/api/waitlist': (req) => handleWaitlist(req, env.AGENTMAIL_API_KEY),
    '/api/download': handlePublicDownload,
    '/api/invite': (req) => handleInvite(req, { secret: env.INVITE_SECRET, blocked: env.INVITE_BLOCKED }),
  })
  return {
    plugins: [react(), tailwindcss(), api],
  }
})

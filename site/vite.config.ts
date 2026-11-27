import { defineConfig, loadEnv, type Plugin } from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'
import { handleWaitlist } from './api/waitlist'

// Serves api/waitlist.ts at /api/waitlist during `npm run dev` / `vite preview`,
// the same way a Vercel function would in production. The API key comes from the
// shell or from site/.env.local (no VITE_ prefix, so it never enters the bundle).
function waitlistApi(apiKey: string | undefined): Plugin {
  // Block body on purpose: a function returned from configureServer is treated as a post-hook.
  const mount = (server: { middlewares: { use: (path: string, fn: (req: any, res: any) => void) => void } }): void => {
    server.middlewares.use('/api/waitlist', async (req, res) => {
      const chunks: Buffer[] = []
      for await (const c of req) chunks.push(c as Buffer)
      const request = new Request(`http://localhost${req.url ?? ''}`, {
        method: req.method,
        headers: Object.entries(req.headers as Record<string, string | string[] | undefined>).flatMap(([k, v]) =>
          v === undefined ? [] : (Array.isArray(v) ? v : [v]).map((x) => [k, x] as [string, string]),
        ),
        body: req.method === 'POST' ? Buffer.concat(chunks) : undefined,
      })
      const response = await handleWaitlist(request, apiKey)
      res.statusCode = response.status
      res.setHeader('Content-Type', 'application/json')
      res.end(await response.text())
    })
  }
  return { name: 'waitlist-api', configureServer: mount, configurePreviewServer: mount }
}

export default defineConfig(({ mode }) => {
  const env = loadEnv(mode, process.cwd(), '')
  return {
    plugins: [react(), tailwindcss(), waitlistApi(process.env.AGENTMAIL_API_KEY || env.AGENTMAIL_API_KEY)],
  }
})

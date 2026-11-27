// Everything the demo pretends to know: the project, its files, the agents,
// themes and the scripted conversations. Nothing here talks to a real agent.

export type Palette = { bg: string; fg: string; accent: string }

export const THEMES: { id: string; name: string; palette?: Palette }[] = [
  { id: 'system', name: 'System' },
  { id: 'light', name: 'Light', palette: { bg: '#ffffff', fg: '#1d1d1f', accent: '#4a6cf7' } },
  { id: 'dark', name: 'Dark', palette: { bg: '#161618', fg: '#f2f2f4', accent: '#7b93ff' } },
  { id: 'paper', name: 'Paper', palette: { bg: '#f5efe3', fg: '#3a3128', accent: '#c0612b' } },
  { id: 'mist', name: 'Mist', palette: { bg: '#edf1f5', fg: '#1e2833', accent: '#2f74d0' } },
  { id: 'rose', name: 'Rose', palette: { bg: '#faf1f2', fg: '#3b2a2f', accent: '#cf3f68' } },
  { id: 'midnight', name: 'Midnight', palette: { bg: '#0e1320', fg: '#d9e0ee', accent: '#6aa4ff' } },
  { id: 'graphite', name: 'Graphite', palette: { bg: '#1a1a1a', fg: '#e4e4e4', accent: '#f2a33a' } },
  { id: 'forest', name: 'Forest', palette: { bg: '#111d17', fg: '#d5e4d9', accent: '#58cf94' } },
  { id: 'dusk', name: 'Dusk', palette: { bg: '#1c1828', fg: '#e2dcf0', accent: '#b996ff' } },
  { id: 'ember', name: 'Ember', palette: { bg: '#000000', fg: '#e8ecef', accent: '#f12307' } },
]

export const AGENTS: { id: string; name: string; models: string[] }[] = [
  { id: 'fx', name: 'fx', models: ['auto'] },
  { id: 'opencode', name: 'OpenCode', models: ['auto'] },
  { id: 'claude', name: 'Claude Code', models: ['Opus 5.5', 'Sonnet 5.5', 'Haiku 5.5'] },
  { id: 'codex', name: 'Codex', models: ['default'] },
]

export const COMMANDS = [
  { name: '/clear', detail: 'Start over with an empty conversation' },
  { name: '/review', detail: 'Review the changes on this branch' },
  { name: '/init', detail: 'Write an AGENTS.md that explains this project' },
  { name: '/compact', detail: 'Summarise the conversation to free up context' },
  { name: '/help', detail: 'What you can ask for' },
]

// ---------- files ----------

export type FileNode = { name: string; children?: FileNode[] }

export const TREE: FileNode[] = [
  { name: 'public', children: [{ name: 'favicon.svg' }] },
  {
    name: 'src',
    children: [
      { name: 'components', children: [{ name: 'Header.tsx' }, { name: 'SignupForm.tsx' }, { name: 'Button.tsx' }] },
      { name: 'styles', children: [{ name: 'theme.css' }] },
      { name: 'App.tsx' },
      { name: 'main.tsx' },
    ],
  },
  { name: '.gitignore' },
  { name: 'index.html' },
  { name: 'package.json' },
  { name: 'README.md' },
  { name: 'vite.config.ts' },
]

export const FILE_LIST = [
  'src/components/SignupForm.tsx',
  'src/components/Header.tsx',
  'src/components/Button.tsx',
  'src/styles/theme.css',
  'src/App.tsx',
  'src/main.tsx',
  'index.html',
  'package.json',
  'README.md',
  'vite.config.ts',
]

export const CONTENTS: Record<string, string> = {
  'src/components/SignupForm.tsx': `import { useState } from 'react'
import { Button } from './Button'

export function SignupForm() {
  const [email, setEmail] = useState('')
  const [sent, setSent] = useState(false)

  async function submit() {
    await fetch('/api/signup', {
      method: 'POST',
      body: JSON.stringify({ email }),
    })
    setSent(true)
  }

  return (
    <form onSubmit={(e) => { e.preventDefault(); submit() }}>
      <input value={email} onChange={(e) => setEmail(e.target.value)} />
      <Button type="submit">Create account</Button>
      {sent && <p>Check your inbox.</p>}
    </form>
  )
}`,
  'src/components/Header.tsx': `import { ThemeToggle } from './ThemeToggle'

export function Header() {
  return (
    <header className="header">
      <a href="/">my-app</a>
      <ThemeToggle />
    </header>
  )
}`,
  'src/components/Button.tsx': `export function Button(props: React.ButtonHTMLAttributes<HTMLButtonElement>) {
  return <button className="btn" {...props} />
}`,
  'src/styles/theme.css': `:root {
  --bg: #ffffff;
  --fg: #1d1d1f;
}

[data-theme="dark"] {
  --bg: #161618;
  --fg: #f2f2f4;
}`,
  'src/App.tsx': `import { Header } from './components/Header'
import { SignupForm } from './components/SignupForm'

export default function App() {
  return (
    <>
      <Header />
      <main>
        <h1>Join the waitlist</h1>
        <SignupForm />
      </main>
    </>
  )
}`,
  'src/main.tsx': `import { createRoot } from 'react-dom/client'
import App from './App'
import './styles/theme.css'

createRoot(document.getElementById('root')!).render(<App />)`,
  'index.html': `<!doctype html>
<html>
  <body>
    <div id="root"></div>
    <script type="module" src="/src/main.tsx"></script>
  </body>
</html>`,
  'package.json': `{
  "name": "my-app",
  "private": true,
  "scripts": {
    "dev": "vite",
    "build": "vite build",
    "test": "vitest run"
  }
}`,
  'README.md': `# my-app

A small waitlist page.

    npm install
    npm run dev`,
  'vite.config.ts': `import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

export default defineConfig({ plugins: [react()] })`,
  '.gitignore': `node_modules
dist`,
  'public/favicon.svg': `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="7"/></svg>`,
}

// ---------- changes ----------

export type Change = { path: string; add: number; del: number; status: 'M' | 'A' | 'U' }

export const INITIAL_CHANGES: Change[] = [{ path: 'README.md', add: 3, del: 1, status: 'M' }]

// ---------- conversations ----------

export type Step = { label: string; detail?: string; add?: number; del?: number }

export type Effect =
  | { kind: 'change'; change: Change }
  | { kind: 'browser'; url: string; click?: boolean }
  | { kind: 'terminal'; lines: string[] }

export type Script = {
  id: string
  title: string
  suggestion: string
  match: RegExp
  steps: { step: Step; effects?: Effect[] }[]
  reply: string
  diff?: { path: string; lines: { t: '+' | '-' | ' '; s: string }[] }
}

export const SCRIPTS: Script[] = [
  {
    id: 'signup',
    title: 'Fix sign-up on mobile',
    suggestion: 'The sign-up button does nothing on mobile. Fix it and check it in the browser.',
    match: /sign.?up|button|mobile|click/i,
    steps: [
      { step: { label: 'Read', detail: 'src/components/SignupForm.tsx' } },
      { step: { label: 'Read', detail: 'src/components/Button.tsx' } },
      {
        step: { label: 'Edit', detail: 'SignupForm.tsx', add: 5, del: 2 },
        effects: [{ kind: 'change', change: { path: 'src/components/SignupForm.tsx', add: 5, del: 2, status: 'M' } }],
      },
      { step: { label: 'browser_open', detail: 'localhost:5173/signup' }, effects: [{ kind: 'browser', url: 'localhost:5173/signup' }] },
      { step: { label: 'browser_click', detail: '[7] "Create account"' }, effects: [{ kind: 'browser', url: 'localhost:5173/signup', click: true }] },
    ],
    reply:
      'The submit handler was attached to `onMouseDown`, which touch screens never fire. It now listens for the form\'s `submit` event, so the button, the Return key and taps all work. I opened the page in the browser panel and clicked **Create account**: the request went through and the confirmation shows.',
    diff: {
      path: 'src/components/SignupForm.tsx',
      lines: [
        { t: ' ', s: '  return (' },
        { t: '-', s: '    <form>' },
        { t: '-', s: '      <Button onMouseDown={submit}>Create account</Button>' },
        { t: '+', s: '    <form onSubmit={(e) => {' },
        { t: '+', s: '      e.preventDefault()' },
        { t: '+', s: '      submit()' },
        { t: '+', s: '    }}>' },
        { t: '+', s: '      <Button type="submit">Create account</Button>' },
      ],
    },
  },
  {
    id: 'dark',
    title: 'Add a dark mode toggle',
    suggestion: 'Add a dark mode toggle to the header and remember the choice.',
    match: /dark|theme|toggle|mode/i,
    steps: [
      { step: { label: 'Read', detail: 'src/components/Header.tsx' } },
      { step: { label: 'Read', detail: 'src/styles/theme.css' } },
      {
        step: { label: 'Write', detail: 'ThemeToggle.tsx', add: 18 },
        effects: [{ kind: 'change', change: { path: 'src/components/ThemeToggle.tsx', add: 18, del: 0, status: 'A' } }],
      },
      {
        step: { label: 'Edit', detail: 'Header.tsx', add: 2 },
        effects: [{ kind: 'change', change: { path: 'src/components/Header.tsx', add: 2, del: 0, status: 'M' } }],
      },
      {
        step: { label: 'Run', detail: 'npm test' },
        effects: [{ kind: 'terminal', lines: ['$ npm test', ' ✓ ThemeToggle.test.tsx (3)', ' ✓ SignupForm.test.tsx (4)', ' Tests  7 passed'] }],
      },
    ],
    reply:
      'There\'s a new `ThemeToggle` in the header. It flips `data-theme` on the page, saves the choice in `localStorage`, and starts from the system setting the first time. The tests pass.',
  },
  {
    id: 'slow',
    title: 'Why is the build slow?',
    suggestion: 'Why is the build slow?',
    match: /slow|build|fast|speed|perf/i,
    steps: [
      { step: { label: 'Read', detail: 'vite.config.ts' } },
      { step: { label: 'Read', detail: 'package.json' } },
      {
        step: { label: 'Run', detail: 'npm run build -- --profile' },
        effects: [{ kind: 'terminal', lines: ['$ npm run build -- --profile', 'vite v6 building for production…', '✓ 412 modules transformed.', 'dist/assets/index.js   1,284 kB', '✓ built in 9.81s'] }],
      },
    ],
    reply:
      'Most of the 9.8 seconds goes to one 1.3 MB bundle: the icon library is imported as a whole in `Header.tsx`. Importing the two icons you use by path, or lazy-loading the settings page, should bring it down to about 2 seconds. Want me to do that?',
  },
]

export const FALLBACK = {
  steps: [
    { step: { label: 'Read', detail: 'README.md' } },
    { step: { label: 'Search', detail: 'the project for related code' } },
  ],
  reply:
    "This is a demo, so there's no real agent behind it. In gx, the agent you picked would get to work here: reading files, running commands in its own terminal and checking pages in the browser panel. Try one of the suggestions to see a whole run play out.",
}

export const HISTORY = [
  { title: 'Fix sign-up on mobile', when: 'just now', script: 'signup' },
  { title: 'Add a dark mode toggle', when: '12m ago', script: 'dark' },
  { title: 'Why is the build slow?', when: '1h ago', script: 'slow' },
  { title: 'Set up the waitlist API', when: 'yesterday', script: null },
  { title: 'Write the README', when: '2d ago', script: null },
]

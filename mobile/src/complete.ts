// The composer's `@` and `/` suggestions, matched on the phone against the
// cached index. A port of src/compose.rs so both apps rank the same way.
import type { Command, HistoryItem, Index } from './host'

export type Kind = 'command' | 'skill' | 'action' | 'file' | 'folder' | 'chat'
export type Trigger = 'slash' | 'file'

export interface Choice {
  kind: Kind
  label: string
  detail: string
  /** A command's text, a file's path, a skill's or chat's name or id. */
  insert: string
}

export const headings: Record<Kind, string> = {
  command: 'Commands', skill: 'Skills', action: 'Vibe', file: 'Files', folder: 'Folders', chat: 'Past chats',
}

/** A picked skill or past chat, sent with the prompt (`chat.send`'s skills and chats). */
export interface Mention { kind: 'skill' | 'chat'; token: string; target: string; label: string }

const space = /\s/

/**
 * The `/word` or `@word` token at `cursor`, if any. A slash command can be
 * typed anywhere (it moves to the front when picked), but not a path like `/usr/bin`.
 */
export function tokenAt(text: string, cursor: number): { trigger: Trigger; start: number; end: number } | undefined {
  let start = cursor
  while (start > 0 && !space.test(text[start - 1]!)) start--
  let end = cursor
  while (end < text.length && !space.test(text[end]!)) end++
  const token = text.slice(start, cursor)
  if (token.startsWith('/') && !token.slice(1).includes('/')) return { trigger: 'slash', start, end }
  if (token.startsWith('@')) return { trigger: 'file', start, end }
  return undefined
}

/** Gap-penalty score for `q` as a subsequence of `s`, or undefined. */
export function fuzzy(s: string, q: string): number | undefined {
  let score = 0
  let last = 0
  let at = 0
  for (const qc of q) {
    const index = s.indexOf(qc, at)
    if (index < 0) return undefined
    score += index - last
    last = index
    at = index + qc.length
  }
  return score
}

interface Slash { name: string; description: string; hint?: string | null; kind: 'command' | 'skill' | 'action' }

/** Agent commands, then skills a command doesn't shadow, then Vibe's own actions. */
export function slashChoices(commands: Command[], index: Index | undefined, query: string): Choice[] {
  const all: Slash[] = commands.map(command => ({ ...command, kind: 'command' as const }))
  for (const skill of index?.skills ?? []) {
    if (!commands.some(command => command.name === skill.name)) all.push({ ...skill, kind: 'skill' })
  }
  for (const action of index?.actions ?? []) all.push({ ...action, kind: 'action' })
  const q = query.toLowerCase()
  const group = { command: 0, skill: 1, action: 2 }
  return all
    .map(entry => {
      const name = entry.name.toLowerCase()
      const rank = name.startsWith(q) ? 0
        : name.includes(q) ? 1
          : q.length > 1 && entry.description.toLowerCase().includes(q) ? 2
            : undefined
      return rank === undefined ? undefined : { entry, key: group[entry.kind] * 10 + rank }
    })
    .filter(item => item !== undefined)
    .sort((a, b) => a.key - b.key)
    .slice(0, 30)
    .map(({ entry }) => ({
      kind: entry.kind,
      label: '/' + entry.name,
      detail: !entry.description && entry.hint ? entry.hint : entry.description,
      insert: entry.kind === 'command' ? `/${entry.name} ` : entry.name,
    }))
}

/**
 * Files and folders matching every character of `query` in order; shorter,
 * name-matching paths first. The desktop shows 7 and 4; the phone's list
 * scrolls, so it asks for more.
 */
export function fileChoices(files: string[], query: string, limit = { files: 7, folders: 4 }): Choice[] {
  const q = query.toLowerCase().replace(/\/+$/, '')
  const scored: { exact: number; score: number; path: string }[] = []
  for (const path of files) {
    const lower = path.toLowerCase().replace(/\/+$/, '')
    const name = lower.slice(lower.lastIndexOf('/') + 1)
    let score = q ? fuzzy(lower, q) : 0
    if (score === undefined) continue
    if (name.startsWith(q)) score -= 1000
    else if (name.includes(q)) score -= 500
    const exact = lower === q ? 0 : name === q ? 1 : 2
    scored.push({ exact, score: score + path.length, path })
  }
  scored.sort((a, b) => a.exact - b.exact || a.score - b.score)
  const files_: Choice[] = []
  const folders: Choice[] = []
  for (const { path } of scored) {
    const folder = path.endsWith('/')
    const bare = path.replace(/\/+$/, '')
    const cut = bare.lastIndexOf('/')
    const choice: Choice = {
      kind: folder ? 'folder' : 'file',
      label: cut < 0 ? bare : bare.slice(cut + 1),
      detail: cut < 0 ? '' : bare.slice(0, cut),
      insert: bare,
    }
    if (folder && folders.length < limit.folders) folders.push(choice)
    else if (!folder && files_.length < limit.files) files_.push(choice)
    if (files_.length >= limit.files && folders.length >= limit.folders) break
  }
  return [...files_, ...folders]
}

/** Past chats matching `query`; the open one isn't offered. */
export function chatChoices(history: HistoryItem[], query: string, current?: string | null): Choice[] {
  const q = query.toLowerCase()
  return history
    .filter(item => item.title?.trim() && item.id !== current && item.session !== current)
    .map((item, order) => {
      const score = q ? fuzzy(item.title!.toLowerCase(), q) : 0
      return score === undefined ? undefined : { item, score: score + order }
    })
    .filter(entry => entry !== undefined)
    .sort((a, b) => a.score - b.score)
    .slice(0, q ? 5 : 3)
    .map(({ item }) => ({ kind: 'chat' as const, label: item.title!, detail: ago(item.updated), insert: item.id }))
}

export function ago(seconds?: number) {
  if (!seconds) return ''
  const s = Math.max(0, Math.floor(Date.now() / 1000) - seconds)
  if (s < 60) return 'just now'
  if (s < 3600) return `${Math.floor(s / 60)}m ago`
  if (s < 86_400) return `${Math.floor(s / 3600)}h ago`
  return `${Math.floor(s / 86_400)}d ago`
}

/**
 * Put `choice` in place of the token, as the desktop does. Returns the new
 * text and, for a skill or chat, the mention to send along.
 */
export function accept(text: string, token: { start: number; end: number }, choice: Choice): { text: string; mention?: Mention } {
  const before = text.slice(0, token.start)
  const after = text.slice(token.end)
  switch (choice.kind) {
    case 'command': {
      // Agents only read a command at the very start.
      if (token.start === 0) return { text: choice.insert + after.replace(/^\s+/, '') }
      const rest = (before + after).trim()
      return { text: choice.insert + rest }
    }
    case 'skill': {
      const label = `/${choice.insert}`
      return { text: `${before}${label} ${after.replace(/^\s+/, '')}`, mention: { kind: 'skill', token: label, target: choice.insert, label: choice.insert } }
    }
    case 'chat': {
      const label = `@${choice.label.replace(/\s+/g, '-').slice(0, 40)}`
      return { text: `${before}${label} ${after.replace(/^\s+/, '')}`, mention: { kind: 'chat', token: label, target: choice.insert, label: choice.label } }
    }
    case 'file': case 'folder':
      return { text: `${before}@${choice.insert}${choice.kind === 'folder' ? '/' : ''} ${after.replace(/^\s+/, '')}` }
    case 'action':
      return { text: (before + after).trim() }
  }
}

/**
 * The prompt as sent: skill and chat tokens become the words the desktop
 * uses, and their names go in `skills` and `chats`.
 */
export function expand(text: string, mentions: Mention[]) {
  let out = text
  const skills: string[] = []
  const chats: string[] = []
  for (const mention of mentions) {
    if (!out.includes(mention.token)) continue
    if (mention.kind === 'skill') {
      out = out.replace(mention.token, `(use the "${mention.target}" skill)`)
      skills.push(mention.target)
    } else {
      out = out.replace(mention.token, `the earlier chat "${mention.label}"`)
      chats.push(mention.target)
    }
  }
  return { text: out, skills, chats }
}

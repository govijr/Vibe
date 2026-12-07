import { memo, useMemo, useState } from 'react'
import { Linking } from 'nitro-ui-core'
import { ScrollView, ScrollViewContent, Text, View } from 'nitro-ui-renderer'
import { marked, type MarkedToken as Token } from 'marked'
import hljs from 'highlight.js/lib/common'
import rust from 'highlight.js/lib/languages/rust'
import swift from 'highlight.js/lib/languages/swift'
import mono from './assets/fonts/JetBrainsMono-Regular.ttf'
import { usePalette, type Palette } from './theme'
import { Press, T } from './ui'

hljs.registerLanguage('rust', rust)
hljs.registerLanguage('swift', swift)

const languages: Record<string, string> = {
  rs: 'rust', ts: 'typescript', tsx: 'typescript', js: 'javascript', jsx: 'javascript',
  py: 'python', rb: 'ruby', sh: 'bash', zsh: 'bash', yml: 'yaml', md: 'markdown',
  html: 'xml', htm: 'xml', svg: 'xml', c: 'c', h: 'c', cc: 'cpp', hpp: 'cpp',
  kt: 'kotlin', kts: 'kotlin', json: 'json', css: 'css', go: 'go', swift: 'swift',
}
const languageFor = (path: string) => languages[path.toLowerCase().split('.').pop() ?? ''] ?? ''
export const isMarkdown = (path: string) => /\.(md|markdown|mdx)$/i.test(path)

function open(url: string) {
  if (/^https?:\/\//i.test(url)) Linking.openURL(url).catch(() => {})
}

type Run = { text: string; strong?: boolean; emphasis?: boolean; code?: boolean; url?: string }
function inline(tokens: Token[], style: Omit<Run, 'text'> = {}): Run[] {
  return tokens.flatMap<Run>(token => {
    switch (token.type) {
      case 'strong': return inline(token.tokens as Token[], { ...style, strong: true })
      case 'em': case 'del': return inline(token.tokens as Token[], { ...style, emphasis: true })
      case 'link': return inline(token.tokens as Token[], { ...style, url: token.href })
      case 'image': return [{ ...style, text: token.text || token.href, url: token.href }]
      case 'codespan': return [{ ...style, code: true, text: token.text }]
      case 'br': return [{ ...style, text: '\n' }]
      case 'text': return token.tokens ? inline(token.tokens as Token[], style) : [{ ...style, text: token.text }]
      default: return [{ ...style, text: token.raw ?? '' }]
    }
  })
}

function Rich({ tokens, size, color, palette, bold = false }: {
  tokens: Token[]; size: number; color: number; palette: Palette; bold?: boolean
}) {
  const runs = inline(tokens)
  if (runs.length === 1 && !runs[0]!.url && !runs[0]!.strong && !runs[0]!.emphasis && !runs[0]!.code)
    return <T size={size} color={color} weight={bold ? 'semibold' : 'regular'}>{runs[0]!.text}</T>
  const children: React.ReactNode[] = []
  runs.forEach((run, index) => {
    // Individual words let Nitro's native labels wrap while retaining inline styles.
    const pieces = run.text.split(/(\s+)/)
    for (let i = 0; i < pieces.length; i += 2) {
      const word = (pieces[i] ?? '') + (pieces[i + 1] ?? '')
      if (!word) continue
      const label = run.code
        ? <Text font={mono} fontSize={size - 1} lineHeight={Math.round(size * 1.4)} color={palette.ink}>{word}</Text>
        : <T size={size} color={run.url ? palette.accent : run.emphasis ? palette.muted : color} weight={bold || run.strong ? 'semibold' : 'regular'}>{word}</T>
      children.push(run.url
        ? <Press key={`${index}:${i}`} onTap={() => open(run.url!)} layout={{ minHeight: 0 }}>{label}</Press>
        : <View key={`${index}:${i}`} style={run.code ? { background: palette.hover, cornerRadius: 4 } : undefined}>{label}</View>)
    }
  })
  return <View layout={{ flexDirection: 'row', flexWrap: 'wrap', alignItems: 'center' }}>{children}</View>
}

function Blocks({ tokens, size, color, palette }: { tokens: Token[]; size: number; color: number; palette: Palette }) {
  return <View layout={{ gap: 10 }}>{tokens.map((token, index) => {
    switch (token.type) {
      case 'space': case 'def': return null
      case 'heading': return <Rich key={index} tokens={token.tokens as Token[]} size={[0, 22, 19, 17, 16, 15, 15][token.depth] ?? 15} color={palette.ink} palette={palette} bold />
      case 'paragraph': return <Rich key={index} tokens={token.tokens as Token[]} size={size} color={color} palette={palette} />
      case 'text': return <Rich key={index} tokens={(token.tokens ?? [token]) as Token[]} size={size} color={color} palette={palette} />
      case 'code': return <CodeText key={index} text={token.text} language={token.lang?.split(/\s+/)[0]} />
      case 'hr': return <View key={index} layout={{ height: 1, marginVertical: 4 }} style={{ background: palette.line }} />
      case 'blockquote': return <View key={index} layout={{ flexDirection: 'row', gap: 10 }}>
        <View layout={{ width: 3 }} style={{ background: palette.line, cornerRadius: 2 }} />
        <View layout={{ flex: 1 }}><Blocks tokens={token.tokens as Token[]} size={size} color={palette.muted} palette={palette} /></View>
      </View>
      case 'list': return <View key={index} layout={{ gap: 8 }}>{token.items.map((item, i) => <View key={i} layout={{ flexDirection: 'row', gap: 8 }}>
        <View layout={{ minWidth: 20 }}><T size={size} color={palette.muted}>{item.task ? item.checked ? '☑' : '☐' : token.ordered ? `${Number(token.start || 1) + i}.` : '•'}</T></View>
        <View layout={{ flex: 1 }}><Blocks tokens={item.tokens.filter(t => t.type !== 'checkbox') as Token[]} size={size} color={color} palette={palette} /></View>
      </View>)}</View>
      case 'table': return <View key={index} layout={{ borderWidth: 1 }} style={{ borderColor: palette.line, cornerRadius: 8 }}>
        {[token.header, ...token.rows].map((row, r) => <View key={r} layout={{ flexDirection: 'row', borderWidth: r ? 1 : 0 }} style={{ borderColor: palette.line, background: r === 0 ? palette.hover : undefined }}>
          {row.map((cell, c) => <View key={c} layout={{ flex: 1, padding: 8 }}><Rich tokens={cell.tokens as Token[]} size={size - 2} color={color} palette={palette} bold={r === 0} /></View>)}
        </View>)}
      </View>
      default: return token.raw ? <T key={index} size={size} color={color}>{token.raw}</T> : null
    }
  })}</View>
}

export const Markdown = memo(function Markdown({ text, size = 15, color }: { text: string; size?: number; color?: number }) {
  const palette = usePalette()
  const tokens = useMemo(() => marked.lexer(text, { gfm: true }) as Token[], [text])
  return <Blocks tokens={tokens} size={size} color={color ?? palette.body} palette={palette} />
})

type HighlightNode = string | { scope?: string; children: HighlightNode[] }
type Segment = { text: string; scope?: string }
function highlightedLines(text: string, language: string): Segment[][] {
  const lines: Segment[][] = [[]]
  const append = (value: string, scope?: string) => {
    value.split('\n').forEach((part, index) => {
      if (index) lines.push([])
      if (part) lines[lines.length - 1]!.push({ text: part, scope })
    })
  }
  if (!language || !hljs.getLanguage(language) || text.length > 100000) { append(text); return lines }
  try {
    const result = hljs.highlight(text, { language, ignoreIllegals: true })
    const root = (result as unknown as { _emitter: { rootNode: HighlightNode } })._emitter.rootNode
    const visit = (node: HighlightNode, scope?: string) => {
      if (typeof node === 'string') append(node, scope)
      else node.children.forEach(child => visit(child, node.scope ?? scope))
    }
    visit(root)
  } catch { return highlightedLines(text, '') }
  return lines
}

/** Source and patch lines preserve indentation and scroll horizontally. */
export function CodeText({ text, path, language, diff = false }: { text: string; path?: string; language?: string; diff?: boolean }) {
  const palette = usePalette()
  const normalized = text.replace(/\r\n?/g, '\n').replace(/\t/g, '    ')
  const [page, setPage] = useState(0)
  const allLines = useMemo(() => normalized.split('\n'), [normalized])
  const pageSize = 250
  const current = Math.min(page, Math.max(0, Math.ceil(allLines.length / pageSize) - 1))
  const raw = allLines.slice(current * pageSize, (current + 1) * pageSize)
  const chunk = raw.join('\n')
  const lines = useMemo(() => highlightedLines(chunk, diff ? '' : (language || (path ? languageFor(path) : ''))), [chunk, language, path, diff])
  const cell = 7.2, lineHeight = 18
  const gutter = diff ? 0 : Math.max(3, String(allLines.length).length + 1)
  const width = Math.max(1, ...raw.map(line => line.length)) * cell + gutter * cell + 24
  const tint = (scope?: string) => {
    if (!scope) return palette.ink
    if (/comment/.test(scope)) return palette.muted
    if (/keyword|literal|built_in|type/.test(scope)) return palette.accent
    if (/string|regexp/.test(scope)) return palette.ok
    if (/number|symbol|attribute/.test(scope)) return palette.danger
    return palette.body
  }
  return <View style={{ background: palette.hover, cornerRadius: 10 }}>
    {language ? <View layout={{ paddingHorizontal: 12, paddingTop: 8 }}><T size={11} color={palette.muted}>{language}</T></View> : null}
    <ScrollView layout={{ height: lines.length * lineHeight + 20, flex: 0 }} showsVerticalScrollIndicator={false}>
      <ScrollViewContent layout={{ width, paddingVertical: 10 }}>
        {lines.map((segments, index) => {
          const line = raw[index] ?? ''
          const change = diff && line.startsWith('+') && !line.startsWith('+++') ? palette.ok : diff && line.startsWith('-') && !line.startsWith('---') ? palette.danger : diff && /^(diff |@@|index |---|\+\+\+)/.test(line) ? palette.accent : undefined
          return <View key={index} layout={{ flexDirection: 'row', height: lineHeight, paddingHorizontal: 12 }}>
            {!diff && <Text font={mono} fontSize={12} lineHeight={lineHeight} color={palette.muted} layout={{ width: gutter * cell }}>{String(current * pageSize + index + 1).padStart(gutter - 1) + ' '}</Text>}
            {segments.map((segment, i) => <Text key={i} font={mono} fontSize={12} lineHeight={lineHeight} color={change ?? tint(segment.scope)} layout={{ width: segment.text.length * cell }}>{segment.text}</Text>)}
          </View>
        })}
      </ScrollViewContent>
    </ScrollView>
    {allLines.length > pageSize && <View layout={{ flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', paddingHorizontal: 12 }}>
      <Press onTap={() => setPage(Math.max(0, current - 1))} layout={{ minHeight: 40 }}><T size={12} color={current ? palette.accent : palette.muted}>Previous</T></Press>
      <T size={12} color={palette.muted}>{`${current * pageSize + 1}–${Math.min((current + 1) * pageSize, allLines.length)} of ${allLines.length}`}</T>
      <Press onTap={() => setPage(Math.min(Math.ceil(allLines.length / pageSize) - 1, current + 1))} layout={{ minHeight: 40 }}><T size={12} color={(current + 1) * pageSize < allLines.length ? palette.accent : palette.muted}>Next</T></Press>
    </View>}
  </View>
}

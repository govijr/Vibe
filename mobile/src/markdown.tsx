import { memo, useMemo, useState } from 'react'
import { Linking } from 'nitro-ui-core'
import { ScrollView, ScrollViewContent, Text, View } from 'nitro-ui-renderer'
import { marked, type MarkedToken as Token } from 'marked'
import hljs from 'highlight.js/lib/common'
import rust from 'highlight.js/lib/languages/rust'
import swift from 'highlight.js/lib/languages/swift'
import mono from './assets/fonts/JetBrainsMono-Regular.ttf'
import { alpha, usePalette, type Palette } from './theme'
import { Icon, Press, T } from './ui'

hljs.registerLanguage('rust', rust)
hljs.registerLanguage('swift', swift)

const languages: Record<string, string> = {
  rs: 'rust', ts: 'typescript', tsx: 'typescript', js: 'javascript', jsx: 'javascript', mjs: 'javascript', cjs: 'javascript',
  py: 'python', rb: 'ruby', sh: 'bash', zsh: 'bash', bash: 'bash', yml: 'yaml', yaml: 'yaml', md: 'markdown', toml: 'ini',
  html: 'xml', htm: 'xml', svg: 'xml', xml: 'xml', c: 'c', h: 'c', cc: 'cpp', cpp: 'cpp', hpp: 'cpp', m: 'objectivec',
  kt: 'kotlin', kts: 'kotlin', java: 'java', json: 'json', css: 'css', scss: 'scss', go: 'go', swift: 'swift', sql: 'sql',
  php: 'php', cs: 'csharp', lua: 'lua', pl: 'perl', r: 'r', diff: 'diff', patch: 'diff', dockerfile: 'dockerfile', makefile: 'makefile',
}
/** Human names for the code header. */
const names: Record<string, string> = {
  typescript: 'TypeScript', javascript: 'JavaScript', rust: 'Rust', python: 'Python', ruby: 'Ruby', bash: 'Shell', yaml: 'YAML',
  markdown: 'Markdown', xml: 'HTML', c: 'C', cpp: 'C++', kotlin: 'Kotlin', java: 'Java', json: 'JSON', css: 'CSS', go: 'Go',
  swift: 'Swift', sql: 'SQL', ini: 'TOML', diff: 'Diff', objectivec: 'Objective-C', php: 'PHP', csharp: 'C#', scss: 'SCSS',
}
export const languageFor = (path: string) => {
  const base = path.toLowerCase().split('/').pop() ?? ''
  if (base === 'dockerfile' || base === 'makefile') return base
  return languages[base.split('.').pop() ?? ''] ?? ''
}
export const languageName = (language: string) => names[language] ?? (language ? language[0]!.toUpperCase() + language.slice(1) : 'Text')
export const isMarkdown = (path: string) => /\.(md|markdown|mdx)$/i.test(path)

function open(url: string) {
  if (/^https?:\/\//i.test(url)) Linking.openURL(url).catch(() => {})
}

/** GitHub's own syntax colors, light and dark. */
function syntax(palette: Palette) {
  return palette.dark
    ? { keyword: 0xff7b72ff, string: 0xa5d6ffff, title: 0xd2a8ffff, number: 0x79c0ffff, comment: 0x8b949eff, attr: 0x7ee787ff, meta: 0xffa657ff }
    : { keyword: 0xcf222eff, string: 0x0a3069ff, title: 0x8250dfff, number: 0x0550aeff, comment: 0x6e7781ff, attr: 0x116329ff, meta: 0x953800ff }
}

type Run = { text: string; strong?: boolean; emphasis?: boolean; code?: boolean; url?: string; strike?: boolean }
function inline(tokens: Token[], style: Omit<Run, 'text'> = {}): Run[] {
  return tokens.flatMap<Run>(token => {
    switch (token.type) {
      case 'strong': return inline(token.tokens as Token[], { ...style, strong: true })
      case 'em': return inline(token.tokens as Token[], { ...style, emphasis: true })
      case 'del': return inline(token.tokens as Token[], { ...style, strike: true })
      case 'link': return inline(token.tokens as Token[], { ...style, url: token.href })
      case 'image': return [{ ...style, text: token.text || token.href, url: token.href }]
      case 'codespan': return [{ ...style, code: true, text: token.text }]
      case 'br': return [{ ...style, text: '\n' }]
      case 'escape': return [{ ...style, text: token.text }]
      case 'html': return [{ ...style, text: token.text.replace(/<[^>]+>/g, '') }]
      case 'text': return token.tokens ? inline(token.tokens as Token[], style) : [{ ...style, text: token.text }]
      default: return [{ ...style, text: (token as { raw?: string }).raw ?? '' }]
    }
  })
}

function Rich({ tokens, size, color, palette, bold = false }: {
  tokens: Token[]; size: number; color: number; palette: Palette; bold?: boolean
}) {
  const runs = inline(tokens)
  const lineHeight = Math.round(size * 1.5)
  // One label when nothing is styled inside: cheaper, and it wraps natively.
  if (runs.every(run => !run.url && !run.strong && !run.emphasis && !run.code && !run.strike))
    return <Text fontSize={size} lineHeight={lineHeight} color={color} fontWeight={bold ? 'semibold' : 'regular'}>{runs.map(run => run.text).join('')}</Text>
  const children: React.ReactNode[] = []
  runs.forEach((run, index) => {
    if (run.code) {
      // A code span stays together, on a soft chip.
      children.push(<View key={`${index}`} layout={{ paddingHorizontal: 5, marginRight: 3, marginVertical: 1 }}
        style={{ background: alpha(palette.faint, palette.dark ? 0x55 : 0x40), cornerRadius: 6 }}>
        <Text font={mono} fontSize={size - 2} lineHeight={lineHeight - 2} color={palette.ink}>{run.text}</Text>
      </View>)
      return
    }
    // Individual words let native labels wrap while keeping inline styles.
    const pieces = run.text.split(/(\s+)/)
    for (let i = 0; i < pieces.length; i += 2) {
      const word = (pieces[i] ?? '') + (pieces[i + 1] ?? '')
      if (!word) continue
      const tint = run.url ? palette.accent : run.strike ? palette.muted : color
      const label = <Text fontSize={size} lineHeight={lineHeight} color={tint}
        fontWeight={bold || run.strong ? 'semibold' : run.url ? 'medium' : 'regular'}>{word}</Text>
      children.push(run.url
        ? <Press key={`${index}:${i}`} onTap={() => open(run.url!)} shrink={1} layout={{ minHeight: 0 }}>{label}</Press>
        : <View key={`${index}:${i}`} style={run.emphasis ? { opacity: 0.8 } : undefined}>{label}</View>)
    }
  })
  return <View layout={{ flexDirection: 'row', flexWrap: 'wrap', alignItems: 'center' }}>{children}</View>
}

const headingSizes = [0, 22, 19, 17, 16, 15, 15]

function Blocks({ tokens, size, color, palette, tight }: { tokens: Token[]; size: number; color: number; palette: Palette; tight?: boolean }) {
  return <View layout={{ gap: tight ? 6 : 12 }}>{tokens.map((token, index) => {
    switch (token.type) {
      case 'space': case 'def': return null
      case 'heading': return <View key={index} layout={{ gap: 6, paddingTop: index ? 6 : 0 }}>
        <Rich tokens={token.tokens as Token[]} size={headingSizes[token.depth] ?? 15} color={palette.ink} palette={palette} bold />
        {token.depth <= 2 && <View layout={{ height: 1 }} style={{ background: palette.line }} />}
      </View>
      case 'paragraph': return <Rich key={index} tokens={token.tokens as Token[]} size={size} color={color} palette={palette} />
      case 'text': return <Rich key={index} tokens={(token.tokens ?? [token]) as Token[]} size={size} color={color} palette={palette} />
      case 'code': return <CodeBlock key={index} text={token.text} language={token.lang?.split(/\s+/)[0]} />
      case 'hr': return <View key={index} layout={{ height: 1, marginVertical: 6 }} style={{ background: palette.line }} />
      case 'blockquote': return <View key={index} layout={{ flexDirection: 'row', gap: 12 }}>
        <View layout={{ width: 3 }} style={{ background: alpha(palette.accent, 0x66), cornerRadius: 2 }} />
        <View layout={{ flex: 1 }}><Blocks tokens={token.tokens as Token[]} size={size} color={palette.muted} palette={palette} /></View>
      </View>
      case 'list': return <View key={index} layout={{ gap: 7 }}>{token.items.map((item, i) => <View key={i} layout={{ flexDirection: 'row', gap: 8 }}>
        <View layout={{ minWidth: token.ordered ? 22 : 14, height: Math.round(size * 1.5), justifyContent: 'center', alignItems: token.ordered ? 'flex-end' : 'center' }}>
          {item.task
            ? <Icon name={item.checked ? 'checkCircle' : 'circle'} size={16} color={item.checked ? palette.ok : palette.faint} />
            : token.ordered
              ? <T size={size} weight="medium" color={palette.muted}>{`${Number(token.start || 1) + i}.`}</T>
              : <View layout={{ width: 5, height: 5 }} style={{ background: palette.muted, cornerRadius: 2.5 }} />}
        </View>
        <View layout={{ flex: 1 }}><Blocks tight tokens={item.tokens.filter(t => t.type !== 'checkbox') as Token[]} size={size} color={item.task && item.checked ? palette.muted : color} palette={palette} /></View>
      </View>)}</View>
      case 'table': return <ScrollView key={index} layout={{ flex: 0 }} showsHorizontalScrollIndicator={false}>
        <ScrollViewContent layout={{ minWidth: '100%' }}>
          <View layout={{ borderWidth: 1, overflow: 'hidden' }} style={{ borderColor: palette.line, cornerRadius: 10 }}>
            {[token.header, ...token.rows].map((row, r) => <View key={r}>
              {r > 0 && <View layout={{ height: 1 }} style={{ background: palette.line }} />}
              <View layout={{ flexDirection: 'row' }} style={{ background: r === 0 ? palette.card : r % 2 ? undefined : alpha(palette.card, 0x80) }}>
                {row.map((cell, c) => <View key={c} layout={{ width: Math.max(110, 320 / row.length), padding: 9 }}>
                  <Rich tokens={cell.tokens as Token[]} size={size - 2} color={color} palette={palette} bold={r === 0} />
                </View>)}
              </View>
            </View>)}
          </View>
        </ScrollViewContent>
      </ScrollView>
      case 'html': return token.text.trim() ? <T key={index} size={size} color={palette.muted}>{token.text.replace(/<[^>]+>/g, '').trim()}</T> : null
      default: return token.raw ? <T key={index} size={size} color={color}>{token.raw}</T> : null
    }
  })}</View>
}

export const Markdown = memo(function Markdown({ text, size = 16, color }: { text: string; size?: number; color?: number }) {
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

function useTint() {
  const palette = usePalette()
  const colors = syntax(palette)
  return (scope?: string) => {
    if (!scope) return palette.ink
    if (/comment|quote/.test(scope)) return colors.comment
    if (/keyword|selector-tag|built_in|literal/.test(scope)) return colors.keyword
    if (/string|regexp|char/.test(scope)) return colors.string
    if (/title|function|class|section/.test(scope)) return colors.title
    if (/number|symbol|variable|template-variable|bullet/.test(scope)) return colors.number
    if (/attr|attribute|property|name|tag/.test(scope)) return colors.attr
    if (/meta|type|params/.test(scope)) return colors.meta
    return palette.ink
  }
}

const CELL = 7.2
const LINE = 19

/** A fenced block in a reply: a header with the language, then the code, scrolling sideways. */
function CodeBlock({ text, language }: { text: string; language?: string }) {
  const palette = usePalette()
  const tint = useTint()
  const normalized = text.replace(/\r\n?/g, '\n').replace(/\t/g, '    ').replace(/\n$/, '')
  const raw = useMemo(() => normalized.split('\n'), [normalized])
  const lang = (language && (languages[language.toLowerCase()] ?? language.toLowerCase())) || ''
  const lines = useMemo(() => highlightedLines(normalized, lang), [normalized, lang])
  const width = Math.max(1, ...raw.map(line => line.length)) * CELL + 28
  return <View layout={{ borderWidth: 1, overflow: 'hidden' }} style={{ background: palette.code, borderColor: palette.line, cornerRadius: 14, cornerCurve: 'continuous' }}>
    <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 6, paddingHorizontal: 12, height: 32 }}
      style={{ background: alpha(palette.card, 0xb0) }}>
      <Icon name="code" size={13} color={palette.muted} />
      <T size={12} weight="medium" color={palette.muted}>{languageName(lang)}</T>
      <View layout={{ flex: 1 }} />
      <T size={11} color={palette.faint}>{`${raw.length} line${raw.length === 1 ? '' : 's'}`}</T>
    </View>
    <View layout={{ height: 1 }} style={{ background: palette.line }} />
    <ScrollView layout={{ flex: 0, height: Math.min(lines.length, 400) * LINE + 22 }} showsHorizontalScrollIndicator={false} showsVerticalScrollIndicator={false}>
      <ScrollViewContent layout={{ width, paddingVertical: 11, paddingHorizontal: 14 }}>
        {lines.slice(0, 400).map((segments, index) => <View key={index} layout={{ flexDirection: 'row', height: LINE }}>
          {segments.map((segment, i) => <Text key={i} font={mono} fontSize={12} lineHeight={LINE} color={tint(segment.scope)}
            layout={{ width: segment.text.length * CELL }}>{segment.text}</Text>)}
        </View>)}
      </ScrollViewContent>
    </ScrollView>
  </View>
}

/**
 * A file's source, GitHub-style: line numbers in a gutter, highlighted text,
 * and either sideways scrolling or wrapped lines. Long files page by 300 lines.
 */
export function CodeText({ text, path, language, wrap = false }: { text: string; path?: string; language?: string; wrap?: boolean }) {
  const palette = usePalette()
  const tint = useTint()
  const normalized = text.replace(/\r\n?/g, '\n').replace(/\t/g, '    ')
  const [page, setPage] = useState(0)
  const allLines = useMemo(() => normalized.split('\n'), [normalized])
  const pageSize = 300
  const pages = Math.max(1, Math.ceil(allLines.length / pageSize))
  const current = Math.min(page, pages - 1)
  const raw = allLines.slice(current * pageSize, (current + 1) * pageSize)
  const chunk = raw.join('\n')
  const lang = language || (path ? languageFor(path) : '')
  const lines = useMemo(() => wrap ? [] : highlightedLines(chunk, lang), [chunk, lang, wrap])
  const digits = String(allLines.length).length
  const gutter = Math.max(3, digits) * CELL + 16
  const width = Math.max(1, ...raw.map(line => line.length)) * CELL + gutter + 24
  const number = (index: number) => <View layout={{ width: gutter, paddingRight: 10, alignItems: 'flex-end' }}>
    <Text font={mono} fontSize={11.5} lineHeight={LINE} color={palette.faint}>{String(current * pageSize + index + 1)}</Text>
  </View>
  const pager = pages > 1 && <View layout={{ flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', paddingHorizontal: 8 }}>
    <Press onTap={() => setPage(Math.max(0, current - 1))} layout={{ minHeight: 44, paddingHorizontal: 10, flexDirection: 'row', gap: 4, alignItems: 'center' }}>
      <Icon name="chevronLeft" size={14} color={current ? palette.accent : palette.faint} />
      <T size={13} weight="medium" color={current ? palette.accent : palette.faint}>Previous</T>
    </Press>
    <T size={12} color={palette.muted}>{`${current * pageSize + 1}–${Math.min((current + 1) * pageSize, allLines.length)} of ${allLines.length}`}</T>
    <Press onTap={() => setPage(Math.min(pages - 1, current + 1))} layout={{ minHeight: 44, paddingHorizontal: 10, flexDirection: 'row', gap: 4, alignItems: 'center' }}>
      <T size={13} weight="medium" color={current < pages - 1 ? palette.accent : palette.faint}>Next</T>
      <Icon name="chevronRight" size={14} color={current < pages - 1 ? palette.accent : palette.faint} />
    </Press>
  </View>
  return <View>
    {wrap
      ? <View layout={{ paddingVertical: 10 }}>
        {raw.map((line, index) => <View key={index} layout={{ flexDirection: 'row', paddingRight: 12 }}>
          {number(index)}
          <View layout={{ flex: 1 }}><Text font={mono} fontSize={12} lineHeight={LINE} color={palette.ink}>{line || ' '}</Text></View>
        </View>)}
      </View>
      : <ScrollView layout={{ height: lines.length * LINE + 20, flex: 0 }} showsVerticalScrollIndicator={false} showsHorizontalScrollIndicator={false}>
        <ScrollViewContent layout={{ width, paddingVertical: 10 }}>
          {lines.map((segments, index) => <View key={index} layout={{ flexDirection: 'row', height: LINE, paddingRight: 12 }}>
            {number(index)}
            {segments.map((segment, i) => <Text key={i} font={mono} fontSize={12} lineHeight={LINE} color={tint(segment.scope)}
              layout={{ width: segment.text.length * CELL }}>{segment.text}</Text>)}
          </View>)}
        </ScrollViewContent>
      </ScrollView>}
    {pager ? <View layout={{ height: 1 }} style={{ background: palette.line }} /> : null}
    {pager}
  </View>
}

export { mono, CELL as MONO_CELL, LINE as MONO_LINE }

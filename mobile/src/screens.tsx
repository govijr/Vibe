import { useEffect, useMemo, useState } from 'react'
import { Linking } from 'nitro-ui-core'
import { ScrollView, ScrollViewContent, Text, View } from 'nitro-ui-renderer'
import type { Agent, Branches, Chat, Entry, HistoryItem, Preview, Project } from './host'
import { useQuery } from './store'
import { CodeText, isMarkdown, languageFor, languageName, Markdown, mono, MONO_CELL, MONO_LINE } from './markdown'
import { fileChoices } from './complete'
import { alpha, usePalette, type Palette } from './theme'
import {
  Appear, Badge, Card, CardRow, EmptyState, formatBytes, Icon, IconTile, Pill, Press, Pulse, SearchField, SectionTitle,
  Segmented, SkeletonList, Skeleton, T, type IconName,
} from './ui'
import { type Session, message, busy } from './session'
import { useHistory, useIndex } from './queries'
import { statusLabel } from './conversation'
import { ago } from './home'

function Page({ children, gap = 14 }: { children: React.ReactNode; gap?: number }) {
  return <ScrollView layout={{ flex: 1 }} showsVerticalScrollIndicator={false}>
    <ScrollViewContent layout={{ paddingHorizontal: 16, paddingTop: 4, paddingBottom: 40, gap }}>{children}</ScrollViewContent>
  </ScrollView>
}

export function Empty({ text }: { text: string }) {
  const palette = usePalette()
  return <View layout={{ paddingVertical: 40 }}><T size={14} color={palette.muted} align="center">{text}</T></View>
}

// ---------- files: like browsing a repository on GitHub ----------

/** An icon and color for a file, by what it is. */
export function fileIcon(name: string, palette: Palette, directory = false): { icon: IconName; color: number } {
  if (directory) return { icon: 'folder', color: palette.accent }
  const lower = name.toLowerCase()
  if (/^readme/.test(lower) || /\.(md|mdx|markdown|txt|rst)$/.test(lower)) return { icon: 'book', color: palette.muted }
  if (/\.(png|jpe?g|gif|webp|svg|ico|heic|bmp)$/.test(lower)) return { icon: 'image', color: palette.purple }
  if (/(\.lock|lock\.json|\.lockb)$/.test(lower) || /^\.env/.test(lower)) return { icon: 'lock', color: palette.warn }
  if (/\.(json|ya?ml|toml|ini|xml|plist|cfg|conf)$/.test(lower) || /^\./.test(lower)) return { icon: 'textLines', color: palette.muted }
  if (languageFor(name)) return { icon: 'code', color: palette.ok }
  return { icon: 'file', color: palette.muted }
}

/** Path segments as tappable crumbs, the project first. */
function Breadcrumbs({ project, path, onPath }: { project: Project; path: string; onPath: (path: string) => void }) {
  const palette = usePalette()
  const parts = path ? path.split('/') : []
  return <ScrollView layout={{ flex: 0, height: 36 }} showsHorizontalScrollIndicator={false}>
    <ScrollViewContent layout={{ flexDirection: 'row', alignItems: 'center', height: 36, paddingRight: 16 }}>
      <Press onTap={() => onPath('')} radius={8} layout={{ minHeight: 32, paddingHorizontal: 4, flexDirection: 'row', alignItems: 'center', gap: 6 }}>
        <Icon name="book" size={15} color={palette.muted} />
        <T size={15} weight={parts.length ? 'medium' : 'semibold'} color={parts.length ? palette.accent : palette.ink}>{project.label ?? project.name}</T>
      </Press>
      {parts.map((part, index) => <View key={index} layout={{ flexDirection: 'row', alignItems: 'center' }}>
        <T size={15} color={palette.faint}>/</T>
        <Press onTap={() => onPath(parts.slice(0, index + 1).join('/'))} radius={8} layout={{ minHeight: 32, paddingHorizontal: 4 }}>
          <T size={15} weight={index === parts.length - 1 ? 'semibold' : 'medium'} color={index === parts.length - 1 ? palette.ink : palette.accent}>{part}</T>
        </Press>
      </View>)}
    </ScrollViewContent>
  </ScrollView>
}

export function Files({ session, project, onError, initialFile }: {
  session: Session; project: Project; onError: (error: string) => void; initialFile?: string
}) {
  const palette = usePalette()
  const { api, store } = session
  const [path, setPath] = useState(() => initialFile ? initialFile.split('/').slice(0, -1).join('/') : '')
  const [file, setFile] = useState<string | undefined>(initialFile)
  const [query, setQuery] = useState('')
  const { data: listing } = useQuery(store, `files:${project.id}:${path}`, [`index:${project.id}`],
    () => api.call<{ entries: Entry[]; total: number }>('files.list', { project: project.id, path }))
  const { data: branches } = useQuery<Branches>(store, `git:${project.id}`, [`git:${project.id}`],
    () => api.call<Branches>('git.branches', { project: project.id }))
  const { data: index } = useIndex(session, query ? project.id : undefined)
  // More of a long folder, fetched on request.
  const [extra, setExtra] = useState<Entry[]>([])
  const [loadingMore, setLoadingMore] = useState(false)
  useEffect(() => setExtra([]), [path, listing])
  const loaded = [...(listing?.entries ?? []), ...extra]
  const more = async () => {
    if (loadingMore) return
    setLoadingMore(true)
    try {
      const next = await api.call<{ entries: Entry[] }>('files.list', { project: project.id, path, offset: loaded.length })
      setExtra(old => [...old, ...next.entries])
    } catch (error) { onError(message(error)) } finally { setLoadingMore(false) }
  }
  const entries = useMemo(() => [...loaded].sort((a, b) =>
    a.directory === b.directory ? a.name.localeCompare(b.name, undefined, { sensitivity: 'base' }) : a.directory ? -1 : 1),
  // eslint-disable-next-line react-hooks/exhaustive-deps
  [listing, extra])
  const readme = entries.find(entry => !entry.directory && /^readme(\.(md|markdown|txt))?$/i.test(entry.name))
  const readmePath = readme ? (path ? `${path}/${readme.name}` : readme.name) : undefined
  const { data: readmeText } = useQuery(store, readmePath && !file ? `file:${project.id}:${readmePath}` : undefined, [`index:${project.id}`],
    () => api.text(project.id, readmePath!).catch(() => ''))
  const join = (name: string) => path ? `${path}/${name}` : name

  if (file) return <FileView session={session} project={project} file={file} onError={onError}
    onPath={next => { setFile(undefined); setPath(next) }} />

  const results = query ? fileChoices(index?.files ?? [], query, { files: 60, folders: 12 }) : []
  return <Page>
    <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 8 }}>
      {branches?.repo !== false && <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 6, height: 32, paddingHorizontal: 11 }}
        style={{ background: palette.card, cornerRadius: 16 }}>
        <Icon name="branch" size={14} color={palette.muted} />
        <T size={13} weight="medium" color={palette.body} lines={1}>{branches?.current ?? project.branch ?? 'branch'}</T>
      </View>}
      {branches?.dirty ? <Badge text={`${branches.dirty} changed`} tone="warn" /> : null}
    </View>
    <SearchField placeholder="Go to file" value={query} onChange={setQuery} />
    {query
      ? <View>
        {!index ? <SkeletonList rows={3} />
          : results.length === 0 ? <EmptyState icon="search" title="No matching files" body={`Nothing in ${project.name} matches “${query}”.`} />
            : <Card>{results.map(choice => {
              const folder = choice.kind === 'folder'
              const look = fileIcon(choice.label, palette, folder)
              return <FileRow key={`${choice.kind}:${choice.insert}`} icon={look.icon} color={look.color} name={choice.label} detail={choice.detail}
                chevron={folder} onTap={() => {
                  const target = choice.insert.replace(/\/$/, '')
                  setQuery('')
                  if (folder) setPath(target)
                  else { setPath(target.split('/').slice(0, -1).join('/')); setFile(target) }
                }} />
            })}</Card>}
      </View>
      : <>
        <Breadcrumbs project={project} path={path} onPath={setPath} />
        {!listing ? <SkeletonList rows={6} />
          : entries.length === 0 ? <EmptyState icon="folder" title="Empty folder" />
            : <Appear key={path} from={{ x: 14, y: 0 }} duration={0.32}>
              <View layout={{ overflow: 'hidden', borderWidth: 1 }} style={{ borderColor: palette.line, cornerRadius: 16, cornerCurve: 'continuous' }}>
                {path ? <FileRow icon="chevronUp" color={palette.muted} name=".." onTap={() => setPath(path.split('/').slice(0, -1).join('/'))} /> : null}
                {entries.map((entry, index) => {
                  const look = fileIcon(entry.name, palette, entry.directory)
                  return <View key={entry.name}>
                    {(index > 0 || path) && <View layout={{ height: 1 }} style={{ background: palette.line }} />}
                    <FileRow icon={look.icon} color={look.color} name={entry.name} chevron={entry.directory}
                      onTap={() => entry.directory ? setPath(join(entry.name)) : setFile(join(entry.name))} />
                  </View>
                })}
                {listing.total > loaded.length && <>
                  <View layout={{ height: 1 }} style={{ background: palette.line }} />
                  <Press onTap={() => void more()} radius={0} shrink={1} layout={{ minHeight: 48, alignItems: 'center' }}>
                    <T size={14} weight="medium" color={palette.accent}>{loadingMore ? 'Loading…' : `Show ${Math.min(listing.total - loaded.length, 200)} more of ${listing.total}`}</T>
                  </Press>
                </>}
              </View>
            </Appear>}
        {readme && <View layout={{ borderWidth: 1, overflow: 'hidden' }} style={{ borderColor: palette.line, cornerRadius: 16 }}>
          <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 8, paddingHorizontal: 14, height: 44 }} style={{ background: palette.card }}>
            <Icon name="book" size={16} color={palette.muted} />
            <T size={14} weight="semibold">{readme.name}</T>
          </View>
          <View layout={{ padding: 16 }}>
            {readmeText === undefined ? <View layout={{ gap: 8 }}><Skeleton width="60%" /><Skeleton /><Skeleton width="80%" /></View>
              : isMarkdown(readme.name) ? <Markdown text={readmeText} size={15} />
                : <T size={14} color={palette.body}>{readmeText}</T>}
          </View>
        </View>}
      </>}
  </Page>
}

function FileRow({ icon, color, name, detail, chevron, onTap }: {
  icon: IconName; color: number; name: string; detail?: string; chevron?: boolean; onTap: () => void
}) {
  const palette = usePalette()
  return <Press onTap={onTap} radius={0} shrink={1} layout={{ flexDirection: 'row', alignItems: 'center', gap: 12, paddingHorizontal: 14, minHeight: 48 }}>
    <Icon name={icon} size={18} color={color} />
    <View layout={{ flex: 1, gap: 1 }}>
      <T size={15} lines={1} color={palette.ink}>{name}</T>
      {detail ? <T size={12} lines={1} color={palette.muted}>{detail}</T> : null}
    </View>
    {chevron ? <Icon name="chevronRight" size={13} color={palette.faint} /> : null}
  </Press>
}

/** One file, as GitHub shows it: path, a stats bar, and the source or rendered Markdown. */
function FileView({ session, project, file, onError, onPath }: {
  session: Session; project: Project; file: string; onError: (error: string) => void; onPath: (path: string) => void
}) {
  const palette = usePalette()
  const { api, store } = session
  const { data: text } = useQuery(store, `file:${project.id}:${file}`, [`index:${project.id}`],
    () => api.text(project.id, file).catch(error => { onError(message(error)); return '' }))
  const markdown = isMarkdown(file)
  const [view, setView] = useState<'preview' | 'code'>(markdown ? 'preview' : 'code')
  const [wrap, setWrap] = useState(false)
  const name = file.split('/').pop() ?? file
  const look = fileIcon(name, palette)
  const lines = text ? text.split('\n').length : 0
  const language = languageFor(file)
  return <Page gap={12}>
    <Breadcrumbs project={project} path={file} onPath={next => next !== file && onPath(next)} />
    <View layout={{ borderWidth: 1, overflow: 'hidden' }} style={{ borderColor: palette.line, cornerRadius: 16, cornerCurve: 'continuous' }}>
      <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 10, paddingHorizontal: 12, minHeight: 50 }} style={{ background: palette.card }}>
        <Icon name={look.icon} size={17} color={look.color} />
        <View layout={{ flex: 1, gap: 1 }}>
          <T size={14} weight="semibold" lines={1}>{name}</T>
          <T size={11} color={palette.muted} lines={1}>
            {text === undefined ? 'Loading…' : [`${lines} line${lines === 1 ? '' : 's'}`, formatBytes(text.length), language ? languageName(language) : ''].filter(Boolean).join(' · ')}
          </T>
        </View>
        {!markdown || view === 'code'
          ? <Press onTap={() => setWrap(!wrap)} radius={14} background={wrap ? alpha(palette.accent, 0x1f) : palette.hover}
            layout={{ minHeight: 30, height: 30, paddingHorizontal: 11, flexDirection: 'row', alignItems: 'center', gap: 5 }}>
            <Icon name="textLines" size={13} color={wrap ? palette.accent : palette.muted} />
            <T size={12} weight="semibold" color={wrap ? palette.accent : palette.muted}>Wrap</T>
          </Press> : null}
      </View>
      {markdown && <View layout={{ paddingHorizontal: 12, paddingVertical: 8 }}>
        <Segmented value={view} onChange={setView} options={[{ id: 'preview', label: 'Preview', icon: 'eye' }, { id: 'code', label: 'Code', icon: 'code' }]} />
      </View>}
      <View layout={{ height: 1 }} style={{ background: palette.line }} />
      {text === undefined
        ? <View layout={{ padding: 16, gap: 10 }}>{[70, 90, 55, 80, 40].map((w, i) => <Skeleton key={i} width={`${w}%`} height={11} />)}</View>
        : markdown && view === 'preview' ? <View layout={{ padding: 16 }}><Markdown text={text} size={15} /></View>
          : <View style={{ background: palette.code }}><CodeText text={text} path={file} wrap={wrap} /></View>}
    </View>
  </Page>
}

// ---------- changes: a pull request's "Files changed" ----------

type DiffLine = { kind: 'add' | 'del' | 'ctx' | 'hunk' | 'meta'; text: string; old?: number; new?: number }
type FileDiff = { path: string; from?: string; status: 'added' | 'deleted' | 'renamed' | 'modified' | 'binary'; adds: number; dels: number; lines: DiffLine[] }

/** A combined `git diff` split into files, with line numbers from each hunk header. */
export function parseDiff(diff: string): FileDiff[] {
  const files: FileDiff[] = []
  let file: FileDiff | undefined
  let oldLine = 0, newLine = 0
  for (const line of diff.replace(/\r\n?/g, '\n').split('\n')) {
    const head = /^diff --git a\/(.+?) b\/(.+)$/.exec(line)
    if (head) {
      file = { path: head[2]!, from: head[1] !== head[2] ? head[1] : undefined, status: head[1] !== head[2] ? 'renamed' : 'modified', adds: 0, dels: 0, lines: [] }
      files.push(file)
      continue
    }
    if (!file) continue
    if (line.startsWith('new file mode')) { file.status = 'added'; continue }
    if (line.startsWith('deleted file mode')) { file.status = 'deleted'; continue }
    if (line.startsWith('Binary files')) { file.status = 'binary'; continue }
    if (/^(index |--- |\+\+\+ |similarity |rename |old mode|new mode)/.test(line)) continue
    const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@(.*)$/.exec(line)
    if (hunk) {
      oldLine = Number(hunk[1]); newLine = Number(hunk[2])
      file.lines.push({ kind: 'hunk', text: line })
      continue
    }
    if (line.startsWith('+')) { file.adds++; file.lines.push({ kind: 'add', text: line.slice(1), new: newLine++ }) }
    else if (line.startsWith('-')) { file.dels++; file.lines.push({ kind: 'del', text: line.slice(1), old: oldLine++ }) }
    else if (line.startsWith('\\')) file.lines.push({ kind: 'meta', text: line })
    else if (file.lines.length) file.lines.push({ kind: 'ctx', text: line.slice(1), old: oldLine++, new: newLine++ })
  }
  return files
}

/** GitHub's five little squares: green for additions, red for deletions. */
function DiffStat({ adds, dels }: { adds: number; dels: number }) {
  const palette = usePalette()
  const total = adds + dels
  const green = total ? Math.round((adds / total) * 5) : 0
  const red = total ? Math.min(5 - green, Math.max(dels ? 1 : 0, Math.round((dels / total) * 5))) : 0
  return <View layout={{ flexDirection: 'row', gap: 2 }}>
    {Array.from({ length: 5 }, (_, i) => <View key={i} layout={{ width: 8, height: 8 }}
      style={{ background: i < green ? palette.ok : i < green + red ? palette.danger : palette.hover, cornerRadius: 2 }} />)}
  </View>
}

const statusLook = (status: FileDiff['status'], palette: Palette): { label: string; color: number } => ({
  added: { label: 'A', color: palette.ok }, deleted: { label: 'D', color: palette.danger }, renamed: { label: 'R', color: palette.purple },
  modified: { label: 'M', color: palette.warn }, binary: { label: 'B', color: palette.muted },
})[status]

export function GitChanges({ session, project, onOpenFile }: { session: Session; project: Project; onOpenFile: (path: string) => void }) {
  const palette = usePalette()
  const [error, setError] = useState('')
  const { data, refresh } = useQuery(session.store, `git-diff:${project.id}`, [`git:${project.id}`],
    () => session.api.call<{ repo: boolean; diff: string; truncated: boolean }>('git.diff', { project: project.id })
      .then(result => { setError(''); return result })
      .catch(err => { setError(message(err)); throw err }))
  const [refreshing, setRefreshing] = useState(false)
  const reload = () => {
    setRefreshing(true)
    void refresh().catch(() => {}).finally(() => setRefreshing(false))
  }
  // Files can change outside Vibe, so refresh when this screen opens and on request.
  useEffect(() => { void refresh().catch(() => {}) }, [refresh])
  const files = useMemo(() => data?.diff ? parseDiff(data.diff) : [], [data?.diff])
  const adds = files.reduce((sum, file) => sum + file.adds, 0)
  const dels = files.reduce((sum, file) => sum + file.dels, 0)
  // Large change sets open folded, so the list of files is the first thing seen.
  const isOpen = (file: FileDiff, index: number) => files.length <= 4 ? file.lines.length < 600 : index < 2 && file.lines.length < 300
  const [flipped, setFlipped] = useState<Set<string>>(() => new Set())
  const shown = (file: FileDiff, index: number) => flipped.has(file.path) ? !isOpen(file, index) : isOpen(file, index)
  const flip = (path: string) => setFlipped(old => { const next = new Set(old); if (next.has(path)) next.delete(path); else next.add(path); return next })

  if (error) return <EmptyState icon="xCircle" tone="danger" title="Couldn't load changes"
    body={error.includes('unavailable') ? 'Update and reopen Vibe on your computer to view changes.' : error} action="Try again" onAction={reload} />
  if (!data) return <View layout={{ padding: 16, gap: 12 }}><SkeletonList rows={4} /></View>
  if (!data.repo) return <EmptyState icon="branch" title="Not a Git repository" body={`${project.name} isn't tracked by Git, so there are no changes to show.`} />
  if (!files.length) return <EmptyState icon="checkCircle" tone="ok" title="Working tree clean" body="No uncommitted changes. Everything is committed." action="Refresh" onAction={reload} />

  return <Page gap={12}>
    <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 10, padding: 14 }} style={{ background: palette.card, cornerRadius: 18 }}>
      <IconTile name="diff" size={34} color={palette.warn} background={alpha(palette.warn, 0x1f)} />
      <View layout={{ flex: 1, gap: 2 }}>
        <T size={15} weight="semibold">{`${files.length} file${files.length === 1 ? '' : 's'} changed`}</T>
        <View layout={{ flexDirection: 'row', gap: 8, alignItems: 'center' }}>
          <T size={13} weight="semibold" color={palette.ok}>{`+${adds}`}</T>
          <T size={13} weight="semibold" color={palette.danger}>{`−${dels}`}</T>
          <DiffStat adds={adds} dels={dels} />
        </View>
      </View>
      <Pill icon="refresh" title={refreshing ? 'Refreshing' : 'Refresh'} onTap={reload} />
    </View>
    {files.map((file, index) => {
      const look = statusLook(file.status, palette)
      const open = shown(file, index)
      const slash = file.path.lastIndexOf('/')
      return <View key={file.path} layout={{ borderWidth: 1, overflow: 'hidden' }} style={{ borderColor: palette.line, cornerRadius: 16, cornerCurve: 'continuous' }}>
        <Press onTap={() => flip(file.path)} radius={0} shrink={1} background={palette.card}
          layout={{ flexDirection: 'row', alignItems: 'center', gap: 10, paddingHorizontal: 12, minHeight: 52 }}>
          <Icon name={open ? 'chevronDown' : 'chevronRight'} size={13} color={palette.muted} />
          <View layout={{ width: 20, height: 20, alignItems: 'center', justifyContent: 'center' }} style={{ background: alpha(look.color, 0x26), cornerRadius: 6 }}>
            <T size={11} weight="bold" color={look.color}>{look.label}</T>
          </View>
          <View layout={{ flex: 1, gap: 1 }}>
            <T size={14} weight="semibold" lines={1}>{file.path.slice(slash + 1)}</T>
            {slash > 0 || file.from ? <T size={11} color={palette.muted} lines={1}>{file.from ? `from ${file.from}` : file.path.slice(0, slash)}</T> : null}
          </View>
          <T size={12} weight="semibold" color={palette.ok}>{`+${file.adds}`}</T>
          <T size={12} weight="semibold" color={palette.danger}>{`−${file.dels}`}</T>
        </Press>
        {open && <>
          <View layout={{ height: 1 }} style={{ background: palette.line }} />
          {file.status === 'binary' ? <View layout={{ padding: 14 }}><T size={13} color={palette.muted}>Binary file not shown.</T></View>
            : <DiffBody file={file} />}
          {file.status !== 'deleted' && <>
            <View layout={{ height: 1 }} style={{ background: palette.line }} />
            <Press onTap={() => onOpenFile(file.path)} radius={0} shrink={1} layout={{ minHeight: 42, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 6 }}>
              <Icon name="eye" size={14} color={palette.accent} />
              <T size={13} weight="medium" color={palette.accent}>View file</T>
            </Press>
          </>}
        </>}
      </View>
    })}
    {data.truncated && <T size={12} color={palette.muted} align="center">The diff is long and was cut short. Open Vibe on your computer to see the rest.</T>}
  </Page>
}

function DiffBody({ file }: { file: FileDiff }) {
  const palette = usePalette()
  const lines = file.lines.slice(0, 1500)
  const max = Math.max(...file.lines.map(line => Math.max(line.old ?? 0, line.new ?? 0)), 1)
  const gutter = String(max).length * MONO_CELL + 10
  const width = Math.max(1, ...lines.map(line => line.text.length)) * MONO_CELL + gutter * 2 + 40
  return <View style={{ background: palette.code }}>
    <ScrollView layout={{ flex: 0, height: lines.length * MONO_LINE + 8 }} showsHorizontalScrollIndicator={false} showsVerticalScrollIndicator={false}>
      <ScrollViewContent layout={{ minWidth: width, paddingVertical: 4 }}>
        {lines.map((line, index) => {
          const tint = line.kind === 'add' ? palette.ok : line.kind === 'del' ? palette.danger : line.kind === 'hunk' ? palette.accent : undefined
          const background = line.kind === 'add' ? alpha(palette.ok, 0x1f) : line.kind === 'del' ? alpha(palette.danger, 0x1f) : line.kind === 'hunk' ? alpha(palette.accent, 0x14) : undefined
          return <View key={index} layout={{ flexDirection: 'row', height: MONO_LINE, width }} style={{ background }}>
            {line.kind === 'hunk'
              ? <View layout={{ paddingLeft: 12 }}><Text font={mono} fontSize={11.5} lineHeight={MONO_LINE} color={palette.accent}>{line.text}</Text></View>
              : <>
                <View layout={{ width: gutter, alignItems: 'flex-end', paddingRight: 6 }}>
                  <Text font={mono} fontSize={11} lineHeight={MONO_LINE} color={palette.faint}>{line.old !== undefined ? String(line.old) : ''}</Text>
                </View>
                <View layout={{ width: gutter, alignItems: 'flex-end', paddingRight: 6 }}>
                  <Text font={mono} fontSize={11} lineHeight={MONO_LINE} color={palette.faint}>{line.new !== undefined ? String(line.new) : ''}</Text>
                </View>
                <View layout={{ width: 16, alignItems: 'center' }}>
                  <Text font={mono} fontSize={12} lineHeight={MONO_LINE} color={tint ?? palette.faint}>{line.kind === 'add' ? '+' : line.kind === 'del' ? '−' : ' '}</Text>
                </View>
                <Text font={mono} fontSize={12} lineHeight={MONO_LINE} color={line.kind === 'meta' ? palette.muted : palette.ink}
                  layout={{ width: Math.max(1, line.text.length) * MONO_CELL + 12 }}>{line.text}</Text>
              </>}
          </View>
        })}
      </ScrollViewContent>
    </ScrollView>
    {file.lines.length > lines.length && <View layout={{ padding: 12 }}><T size={12} color={palette.muted}>{`${file.lines.length - lines.length} more lines not shown`}</T></View>}
  </View>
}

// ---------- conversations ----------

export function History({ session, projects, project, chatId, live, onNew, onProjects, onOpen, onTranscript }: {
  session: Session; projects: Project[]; project: Project; chatId?: string; live: Chat[]
  onNew: () => void; onProjects: () => void
  onOpen: (chat: { id: string; project?: string }) => void; onTranscript: (item: HistoryItem, projectId: string) => void
}) {
  const palette = usePalette()
  const [query, setQuery] = useState('')
  const running = live.filter(chat => chat.status !== 'ready' || chat.pending_approvals.length > 0)
  const ordered = [project, ...projects.filter(item => item.id !== project.id)]
  return <Page gap={10}>
    <SearchField placeholder="Search conversations" value={query} onChange={setQuery} />
    <View layout={{ flexDirection: 'row', gap: 10 }}>
      <Pill icon="compose" title="New conversation" primary grow onTap={onNew} />
      <Pill icon="folder" title="Projects" onTap={onProjects} />
    </View>
    {running.length > 0 && !query && <View layout={{ gap: 8, paddingTop: 6 }}>
      <SectionTitle title="Running now" count={running.length} />
      <Card>{running.map(chat => <CardRow key={chat.id} icon="sparkle" iconColor={palette.accent} title={chat.title || 'Untitled conversation'}
        detail={[chat.project_name, chat.agent, statusLabel(chat)].filter(Boolean).join(' · ')}
        trailing={chat.pending_approvals.length ? <Badge text="Approve" tone="accent" solid /> : <Pulse color={palette.accent} />}
        onTap={() => onOpen(chat)} />)}</Card>
    </View>}
    {ordered.map(item => <HistoryProject key={item.id} session={session} project={item} query={query.trim().toLowerCase()}
      initiallyOpen={item.id === project.id} chatId={item.id === project.id ? chatId : undefined}
      live={live} onOpen={onOpen} onTranscript={onTranscript} />)}
  </Page>
}

function HistoryProject({ session, project, query, initiallyOpen, chatId, live, onOpen, onTranscript }: {
  session: Session; project: Project; query: string; initiallyOpen: boolean; chatId?: string; live: Chat[]
  onOpen: (chat: { id: string; project?: string }) => void; onTranscript: (item: HistoryItem, projectId: string) => void
}) {
  const palette = usePalette()
  const [expanded, setExpanded] = useState(initiallyOpen)
  const [showAll, setShowAll] = useState(false)
  const open = expanded || !!query
  const { data: history, loading } = useHistory(session, open ? project.id : undefined)
  const matching = (history ?? []).filter(item => !query || (item.title ?? '').toLowerCase().includes(query))
  const items = showAll || query ? matching : matching.slice(0, 6)
  if (query && history && !matching.length) return null
  return <View layout={{ gap: 6, paddingTop: 8 }}>
    <Press onTap={() => setExpanded(!expanded)} radius={10} shrink={1}
      layout={{ flexDirection: 'row', alignItems: 'center', gap: 8, minHeight: 36, paddingHorizontal: 6 }}>
      <Icon name="folder" size={15} color={palette.muted} />
      <View layout={{ flexShrink: 1 }}><T size={14} weight="semibold" color={palette.body} lines={1}>{project.label ?? project.name}</T></View>
      {history ? <T size={12} color={palette.faint}>{String(matching.length)}</T> : null}
      <View layout={{ flex: 1 }} />
      <Icon name={open ? 'chevronDown' : 'chevronRight'} size={13} color={palette.muted} />
    </Press>
    {open && (loading && !history ? <SkeletonList rows={3} />
      : items.length ? <Card>{[
        ...items.map(item => {
          const active = item.kind === 'chat' && item.id === chatId
          const running = live.find(chat => chat.id === item.id && (!chat.project || chat.project === project.id))
          return <CardRow key={item.id} icon={item.kind === 'chat' ? 'chat' : 'history'} iconColor={active ? palette.accent : undefined}
            title={item.title || 'Untitled conversation'}
            detail={[ago(item.updated), item.agent, item.kind === 'transcript' ? 'Saved on computer' : ''].filter(Boolean).join(' · ') || undefined}
            trailing={running && busy(running) ? <Pulse color={palette.accent} /> : running?.pending_approvals.length ? <Badge text="Approve" solid /> : undefined}
            onTap={() => item.kind === 'chat' ? onOpen({ id: item.id, project: project.id }) : onTranscript(item, project.id)} />
        }),
        ...(!query && matching.length > 6 ? [<CardRow key="more" icon={showAll ? 'chevronUp' : 'chevronDown'} title={showAll ? 'Show less' : `Show all ${matching.length}`}
          trailing={null} onTap={() => setShowAll(!showAll)} />] : []),
      ]}</Card>
        : <View layout={{ paddingHorizontal: 14, paddingVertical: 14 }} style={{ background: palette.card, cornerRadius: 16 }}>
          <T size={13} color={palette.muted}>No conversations yet</T>
        </View>)}
  </View>
}

/** A past conversation the desktop saved, read-only until continued. */
export function Transcript({ session, project, item, agent, onOpen, onError }: {
  session: Session; project: Project; item: HistoryItem; agent?: Agent
  onOpen: (id: string) => void; onError: (error: string) => void
}) {
  const palette = usePalette()
  const { api, store } = session
  const { data } = useQuery(store, `transcript:${project.id}:${item.id}`, [`chats:${project.id}`],
    () => api.call<{ title: string; markdown: string }>('history.read', { project: project.id, id: item.id }))
  const [opening, setOpening] = useState(false)

  async function resume() {
    if (!agent || !item.session || opening) return
    setOpening(true)
    try {
      const { id } = await api.mutate<{ id: string }>('chat.resume', { project: project.id, session: item.session, agent: agent.id })
      onOpen(id)
    } catch (error) { onError(message(error)) } finally { setOpening(false) }
  }

  return <View layout={{ flex: 1 }}>
    <Page>
      <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 10, padding: 14 }} style={{ background: palette.card, cornerRadius: 18 }}>
        <IconTile name="history" size={34} />
        <View layout={{ flex: 1, gap: 2 }}>
          <T size={15} weight="semibold" lines={2}>{item.title || 'Saved conversation'}</T>
          <T size={12} color={palette.muted}>{[ago(item.updated), item.agent, project.name].filter(Boolean).join(' · ')}</T>
        </View>
      </View>
      {data ? <Markdown text={data.markdown} /> : <View layout={{ gap: 10 }}>{[50, 90, 75, 85, 40].map((w, i) => <Skeleton key={i} width={`${w}%`} />)}</View>}
    </Page>
    {item.session && agent && <View layout={{ paddingHorizontal: 16, paddingVertical: 10 }}>
      <Pill large primary icon="sparkle" title={opening ? 'Opening…' : `Continue with ${agent.name}`} onTap={() => void resume()} />
    </View>}
  </View>
}

export function Projects({ projects, current, onPick, onDisconnect, onPreview, onTheme }: {
  projects: Project[]; current?: Project; onPick: (project: Project) => void; onDisconnect: () => void; onPreview?: () => void; onTheme: () => void
}) {
  const palette = usePalette()
  const [query, setQuery] = useState('')
  const needle = query.trim().toLowerCase()
  const matches = (project: Project) => !needle || [project.name, project.label, project.branch, project.parent].some(value => value?.toLowerCase().includes(needle))
  const row = (project: Project) => {
    const tree = project.kind && project.kind !== 'folder'
    const detail = [
      tree ? project.parent : '',
      project.kind === 'codex' ? 'Codex' : project.kind === 'claude' ? 'Claude' : '',
      project.branch,
    ].filter(Boolean).join(' · ')
    const here = project.id === current?.id
    return <CardRow key={project.id} icon={tree ? 'branch' : 'folder'} iconColor={here ? palette.accent : undefined}
      title={tree ? project.label ?? project.name : project.name} detail={detail || undefined}
      trailing={here ? <Icon name="check" size={17} color={palette.accent} /> : project.open ? <Badge text="Open" tone="ok" /> : undefined}
      onTap={() => onPick(project)} />
  }
  const visible = projects.filter(matches)
  const open = visible.filter(project => project.open)
  const folders = visible.filter(project => !project.open && (project.kind ?? 'folder') === 'folder')
  const trees = visible.filter(project => !project.open && project.kind && project.kind !== 'folder')
  return <Page gap={10}>
    <SearchField placeholder="Search projects" value={query} onChange={setQuery} />
    {!projects.length && <EmptyState icon="folder" title="No projects yet" body="Open a folder in Vibe on your computer to see it here." />}
    {open.length > 0 && <><SectionTitle title="Open workspaces" count={open.length} /><Card>{open.map(row)}</Card></>}
    {folders.length > 0 && <><SectionTitle title="Folders" count={folders.length} /><Card>{folders.map(row)}</Card></>}
    {trees.length > 0 && <><SectionTitle title="Worktrees" count={trees.length} /><Card>{trees.map(row)}</Card></>}
    <View layout={{ height: 10 }} />
    <Card>
      <CardRow icon="pencil" title="Appearance" onTap={onTheme} />
      {onPreview ? <CardRow icon="globe" title="Explore with sample data" onTap={onPreview} /> : null}
      <CardRow icon="close" title="Disconnect" danger trailing={null} onTap={onDisconnect} />
    </Card>
  </Page>
}

export function Previews({ session, project, onError }: { session: Session; project: Project; onError: (error: string) => void }) {
  const palette = usePalette()
  const { api, store } = session
  const { data: previews } = useQuery(store, `previews:${project.id}`, [`previews:${project.id}`],
    () => api.call<Preview[]>('previews.list', { project: project.id }))
  const openPreview = (preview: Preview) => {
    if (!preview.share_url.startsWith('https://')) onError('Preview requires HTTPS.')
    else Linking.openURL(preview.share_url).catch(error => onError(message(error)))
  }
  if (!previews) return <View layout={{ padding: 16 }}><SkeletonList rows={2} /></View>
  if (!previews.length) return <EmptyState icon="globe" title="Nothing shared yet"
    body="Run your app on your computer and share it from the Run menu. It shows up here, ready to open on this phone." />
  return <Page gap={10}>
    {previews.map(preview => <Press key={preview.name} onTap={() => openPreview(preview)} radius={20} background={palette.card} shrink={0.98}
      layout={{ padding: 14, gap: 12 }}>
      <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 12 }}>
        <IconTile name="globe" size={38} color={palette.ok} background={alpha(palette.ok, 0x1f)} />
        <View layout={{ flex: 1, gap: 2 }}>
          <T size={16} weight="semibold" lines={1}>{preview.name}</T>
          <T size={12} color={palette.muted} lines={1}>{preview.share_url.replace(/^https:\/\//, '')}</T>
        </View>
        <Badge text="Live" tone="ok" />
      </View>
      <Pill icon="arrowUp" title="Open in browser" onTap={() => openPreview(preview)} />
    </Press>)}
  </Page>
}

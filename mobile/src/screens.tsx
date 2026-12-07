import { useEffect, useState } from 'react'
import { Linking } from 'nitro-ui-core'
import { ScrollView, ScrollViewContent, View } from 'nitro-ui-renderer'
import type { Agent, Chat, Entry, HistoryItem, Preview, Project } from './host'
import { useQuery } from './store'
import { CodeText, isMarkdown, Markdown } from './markdown'
import { usePalette } from './theme'
import { Divider, Dot, Icon, Link, Pill, Press, Row, T } from './ui'
import { type Session, message, busy } from './session'
import { useHistory } from './queries'
import { statusLabel } from './conversation'
function Page({ children }: { children: React.ReactNode }) {
  return <ScrollView layout={{ flex: 1 }}>
    <ScrollViewContent layout={{ paddingHorizontal: 20, paddingBottom: 24 }}>{children}</ScrollViewContent>
  </ScrollView>
}

export function Empty({ text }: { text: string }) {
  const palette = usePalette()
  return <View layout={{ paddingVertical: 40 }}><T size={14} color={palette.muted} align="center">{text}</T></View>
}

function Heading({ text }: { text: string }) {
  const palette = usePalette()
  return <View layout={{ paddingTop: 18, paddingBottom: 4 }}><T size={12} weight="medium" color={palette.muted}>{text}</T></View>
}

export function History({ session, projects, project, chatId, live, onNew, onProjects, onOpen, onTranscript }: {
  session: Session; projects: Project[]; project: Project; chatId?: string; live: Chat[]
  onNew: () => void; onProjects: () => void
  onOpen: (chat: { id: string; project?: string }) => void; onTranscript: (item: HistoryItem, projectId: string) => void
}) {
  const palette = usePalette()
  return <View layout={{ flex: 1 }}>
    <ScrollView layout={{ flex: 1 }}><ScrollViewContent layout={{ paddingHorizontal: 20, paddingBottom: 24 }}>
    <Press onTap={onNew} layout={{ flexDirection: 'row', alignItems: 'center', justifyContent: 'flex-start', gap: 14, minHeight: 52 }}>
      <Icon name="compose" size={20} /><T size={17} weight="medium">New conversation</T>
    </Press>
    <Press onTap={onProjects} layout={{ flexDirection: 'row', alignItems: 'center', justifyContent: 'flex-start', gap: 14, minHeight: 52 }}>
      <Icon name="folder" size={20} /><T size={17} weight="medium">Projects</T>
    </Press>
    {live.some(chat => chat.status !== 'ready' || chat.pending_approvals.length > 0) && <>
      <Heading text="Running now" />
      {live.filter(chat => chat.status !== 'ready' || chat.pending_approvals.length > 0).map(chat =>
        <Row key={chat.id} title={chat.title || 'Untitled conversation'}
          detail={[chat.project_name, chat.agent, statusLabel(chat)].filter(Boolean).join(' · ')}
          badge={chat.pending_approvals.length ? 'Approve' : undefined} onTap={() => onOpen(chat)} />)}
    </>}
    <View layout={{ paddingHorizontal: 4, paddingTop: 16, paddingBottom: 10 }}><T size={13} weight="medium" color={palette.muted}>Chats</T></View>
    {projects.map(item => <HistoryProject key={item.id} session={session} project={item}
      initiallyOpen={item.id === project.id} chatId={item.id === project.id ? chatId : undefined}
      live={live} onOpen={onOpen} onTranscript={onTranscript} />)}
  </ScrollViewContent></ScrollView>
    <View layout={{ paddingHorizontal: 8, paddingVertical: 4, flexDirection: 'row' }} style={{ background: palette.bg }}>
      <Press onTap={onNew} layout={{ flexDirection: 'row', alignItems: 'center', gap: 8, paddingHorizontal: 12, minHeight: 44 }}>
        <Icon name="compose" size={20} color={palette.ink} /><T size={15} weight="medium" color={palette.ink}>New chat</T>
      </Press>
    </View>
  </View>
}

function HistoryProject({ session, project, initiallyOpen, chatId, live, onOpen, onTranscript }: {
  session: Session; project: Project; initiallyOpen: boolean; chatId?: string; live: Chat[]
  onOpen: (chat: { id: string; project?: string }) => void; onTranscript: (item: HistoryItem, projectId: string) => void
}) {
  const palette = usePalette()
  const [expanded, setExpanded] = useState(initiallyOpen)
  const [showAll, setShowAll] = useState(false)
  const { data: history, loading } = useHistory(session, expanded ? project.id : undefined)
  const items = showAll ? history : history?.slice(0, 5)
  return <View layout={{ paddingBottom: 8 }}>
    <Press onTap={() => setExpanded(!expanded)} layout={{ flexDirection: 'row', justifyContent: 'flex-start', alignItems: 'center', gap: 10, minHeight: 44, paddingHorizontal: 4 }}>
      <Icon name="folder" size={17} /><T size={15} weight="medium" color={palette.body} lines={1}>{project.label ?? project.name}</T>
      <Icon name={expanded ? 'chevronDown' : 'chevronLeft'} size={12} />
    </Press>
    {expanded && <View layout={{ gap: 2 }}>
      {loading && !history ? <View layout={{ paddingLeft: 30, paddingVertical: 8 }}><T size={13} color={palette.muted}>Loading…</T></View>
        : items?.length ? items.map(item => {
          const active = item.kind === 'chat' && item.id === chatId
          const running = live.find(chat => chat.id === item.id && (!chat.project || chat.project === project.id))
          return <Press key={item.id} onTap={() => item.kind === 'chat' ? onOpen({ id: item.id, project: project.id }) : onTranscript(item, project.id)}
            background={active ? palette.hover : undefined} radius={10} layout={{ paddingLeft: 30, paddingRight: 10, minHeight: 48, flexDirection: 'row', alignItems: 'center', gap: 8 }}>
            <View layout={{ flex: 1 }}><T size={15} lines={1}>{item.title || 'Untitled conversation'}</T></View>
            {running && busy(running) ? <Dot color={palette.accent} /> : null}
          </Press>
        }) : <View layout={{ paddingLeft: 30, paddingVertical: 8 }}><T size={13} color={palette.muted}>No conversations yet</T></View>}
      {!!history && history.length > 5 && <Press onTap={() => setShowAll(!showAll)} layout={{ paddingLeft: 30, minHeight: 36 }}><T size={13} color={palette.muted}>{showAll ? 'Show less' : 'Show more'}</T></Press>}
    </View>}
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

  return <Page>
    {item.session && agent && <View layout={{ flexDirection: 'row', paddingVertical: 8 }}>
      <Pill primary title={opening ? 'Opening…' : `Continue with ${agent.name}`} onTap={() => void resume()} />
    </View>}
    <Divider />
    <View layout={{ paddingTop: 12 }}>
      {data ? <Markdown text={data.markdown} /> : <T size={14} color={palette.muted}>Loading…</T>}
    </View>
  </Page>
}

export function Projects({ projects, current, onPick, onDisconnect, onPreview, onTheme }: {
  projects: Project[]; current?: Project; onPick: (project: Project) => void; onDisconnect: () => void; onPreview?: () => void; onTheme: () => void
}) {
  const palette = usePalette()
  const row = (project: Project) => {
    const tree = project.kind && project.kind !== 'folder'
    const detail = [
      project.id === current?.id ? 'Current' : project.open ? 'Open' : '',
      tree ? project.parent : '',
      project.kind === 'codex' ? 'Codex' : project.kind === 'claude' ? 'Claude' : '',
      !tree ? project.branch : '',
    ].filter(Boolean).join(' · ')
    return <Row key={project.id} icon={tree ? 'terminal' : 'folder'}
      title={tree ? project.label ?? project.name : project.name} detail={detail || undefined} onTap={() => onPick(project)} />
  }
  const open = projects.filter(project => project.open)
  const folders = projects.filter(project => !project.open && (project.kind ?? 'folder') === 'folder')
  const trees = projects.filter(project => !project.open && project.kind && project.kind !== 'folder')
  return <Page>
    {!projects.length && <Empty text="Open a folder in Vibe on your computer to see it here." />}
    {open.length > 0 && <><Heading text="Open workspaces" />{open.map(row)}</>}
    {folders.length > 0 && <><Heading text="Folders" />{folders.map(row)}</>}
    {trees.length > 0 && <><Heading text="Worktrees" />{trees.map(row)}</>}
    <View layout={{ height: 20 }} />
    <Link title="Theme settings" onTap={onTheme} />
    {onPreview && <Link title="Explore UI with sample data" onTap={onPreview} />}
    <Link title="Disconnect" color={palette.danger} onTap={onDisconnect} />
  </Page>
}

export function GitChanges({ session, project }: { session: Session; project: Project }) {
  const palette = usePalette()
  const [error, setError] = useState('')
  const { data, refresh } = useQuery(session.store, `git-diff:${project.id}`, [`git:${project.id}`],
    () => session.api.call<{ repo: boolean; diff: string; truncated: boolean }>('git.diff', { project: project.id })
      .then(result => { setError(''); return result })
      .catch(err => { setError(message(err)); throw err }))
  // Files can change outside Vibe, so refresh when this screen opens and on request.
  useEffect(() => { void refresh().catch(() => {}) }, [refresh])
  return <Page>
    <View layout={{ flexDirection: 'row', justifyContent: 'space-between', alignItems: 'center', paddingVertical: 8 }}>
      <T size={13} color={palette.muted}>{project.name}</T>
      <Link title="Refresh" onTap={() => void refresh().catch(() => {})} />
    </View>
    {error ? <T size={14} color={palette.danger}>{error.includes('unavailable') ? 'Update and reopen Vibe on your computer to view changes.' : error}</T>
      : !data ? <Empty text="Loading changes…" />
      : !data.repo ? <Empty text="This project is not a Git repository." />
      : !data.diff ? <Empty text="No changes yet." />
      : <><CodeText text={data.diff} diff />{data.truncated && <T size={12} color={palette.muted}>Diff is truncated. Open Vibe on your computer to see the rest.</T>}</>}
  </Page>
}

export function Files({ session, project, onError }: { session: Session; project: Project; onError: (error: string) => void }) {
  const palette = usePalette()
  const { api, store } = session
  const [path, setPath] = useState('')
  const [file, setFile] = useState<string>()
  const { data: listing } = useQuery(store, `files:${project.id}:${path}`, [`index:${project.id}`],
    () => api.call<{ entries: Entry[]; total: number }>('files.list', { project: project.id, path }))
  const { data: text } = useQuery(store, file && `file:${project.id}:${file}`, [`index:${project.id}`],
    () => api.text(project.id, file!).catch(error => { onError(message(error)); return '' }))
  const up = () => setPath(path.split('/').slice(0, -1).join('/'))

  if (file) return <Page>
    <Row icon="chevronLeft" title={file} onTap={() => setFile(undefined)} />
    <Divider />
    <View layout={{ paddingTop: 12 }}>
      {text === undefined ? <T size={14} color={palette.muted}>Loading…</T>
        : isMarkdown(file) ? <Markdown text={text} /> : <CodeText text={text} path={file} />}
    </View>
  </Page>
  return <Page>
    {path ? <><Row icon="chevronLeft" title={path} onTap={up} /><Divider /></> : null}
    {!listing && <Empty text="Loading…" />}
    {listing?.entries.map(entry => <Row key={entry.name} icon={entry.directory ? 'folder' : 'file'} title={entry.name}
      onTap={() => {
        const next = path ? `${path}/${entry.name}` : entry.name
        if (entry.directory) setPath(next)
        else setFile(next)
      }} />)}
    {listing && listing.total > listing.entries.length &&
      <T size={12} color={palette.muted}>{`Showing ${listing.entries.length} of ${listing.total}`}</T>}
  </Page>
}

export function Previews({ session, project, onError }: { session: Session; project: Project; onError: (error: string) => void }) {
  const { api, store } = session
  const { data: previews } = useQuery(store, `previews:${project.id}`, [`previews:${project.id}`],
    () => api.call<Preview[]>('previews.list', { project: project.id }))
  return <Page>
    {previews?.length ? previews.map(preview => <Row key={preview.name} icon="globe" title={preview.name}
      detail={preview.share_url} onTap={() => {
        if (!preview.share_url.startsWith('https://')) onError('Preview requires HTTPS.')
        else Linking.openURL(preview.share_url).catch(error => onError(message(error)))
      }} />) : <Empty text="Share a running app from the Run menu on your computer." />}
  </Page>
}

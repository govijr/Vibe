// The first screen: every workspace on the paired computer, each with its
// conversations and terminals, and a floating glass dock for the rest.
import { useMemo, useRef, useState } from 'react'
import { ScrollView, ScrollViewContent, TextInput, View } from 'nitro-ui-renderer'
import type { TextInputRef } from 'nitro-ui-renderer'
import type { Chat, HistoryItem, Project, Shell } from './host'
import { useQuery } from './store'
import type { Store } from './store'
import type { Host } from './host'
import { usePalette } from './theme'
import { Appear, Badge, Card, CardRow, Glass, GlassButton, GlassGroup, Icon, IconButton, IconTile, PillIcon, Press, Pulse, SkeletonList, T, type MenuSection } from './ui'
import { alpha } from './theme'
type Session = { api: Host; store: Store; preview?: boolean }

const busy = (chat?: Chat) => !!chat && ['starting', 'opening', 'loading', 'working'].includes(chat.status)

/** "adas-macbook-pro.tail1234.ts.net" → "Adas Macbook Pro". */
export function hostName(session: Session) {
  if (session.preview) return 'Sample computer'
  const label = session.api.origin.replace(/^https?:\/\//, '').split(/[.:]/)[0] ?? 'Computer'
  if (label === 'localhost' || /^\d+$/.test(label)) return 'This computer'
  return label.split(/[-_]+/).filter(Boolean).map(word => word[0]!.toUpperCase() + word.slice(1)).join(' ')
}

export function ago(seconds?: number) {
  if (!seconds) return ''
  const minutes = Math.max(0, Math.round((Date.now() / 1000 - seconds) / 60))
  if (minutes < 1) return 'Just now'
  if (minutes < 60) return `${minutes}m ago`
  const hours = Math.round(minutes / 60)
  if (hours < 24) return `${hours}h ago`
  const days = Math.round(hours / 24)
  return days < 7 ? `${days}d ago` : `${Math.round(days / 7)}w ago`
}

export function Home({
  session, projects, live, terminal, online, current,
  onOpenChat, onTranscript, onNewChat, onTerminal, onHistory, onSettings, onMenu,
}: {
  session: Session
  projects: Project[]
  live: Chat[]
  terminal: boolean
  online: boolean
  current?: Project
  onOpenChat: (chat: { id: string; project?: string }) => void
  onTranscript: (item: HistoryItem, project: string) => void
  onNewChat: (project: Project) => void
  onTerminal: (project: Project, shell?: string) => void
  onHistory: (project: Project) => void
  onSettings: () => void
  onMenu: (sections: MenuSection[]) => void
}) {
  const palette = usePalette()
  const [query, setQuery] = useState('')
  const [searching, setSearching] = useState(false)
  const search = useRef<TextInputRef>(null)
  const needle = query.trim().toLowerCase()

  const open = projects.filter(project => project.open)
  const rest = projects.filter(project => !project.open)
  const attention = live.filter(chat => chat.pending_approvals.length > 0 || busy(chat))
  const fallback = current ?? open[0] ?? projects[0]

  const startSearch = () => {
    setSearching(true)
    setTimeout(() => search.current?.focus(), 30)
  }
  const endSearch = () => {
    search.current?.blur()
    search.current?.setText('')
    setQuery('')
    setSearching(false)
  }

  const matches = (project: Project) => !needle || [project.name, project.label, project.branch, project.parent]
    .some(value => value?.toLowerCase().includes(needle))

  return <View layout={{ flex: 1 }}>
    <ScrollView layout={{ flex: 1 }} showsVerticalScrollIndicator={false}>
      <ScrollViewContent layout={{ paddingHorizontal: 16, paddingTop: 6, paddingBottom: 120, gap: 6 }}>
        <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 10, paddingLeft: 6, height: 64 }}>
          <View layout={{ flex: 1, gap: 3 }}>
            <T size={22} display>VIBE</T>
            <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 6 }}>
              {online ? <Pulse color={palette.ok} size={7} /> : <View layout={{ width: 7, height: 7 }} style={{ background: palette.faint, cornerRadius: 3.5 }} />}
              <T size={13} color={palette.muted} lines={1}>{`${hostName(session)} · ${online ? 'Connected' : 'Offline'}`}</T>
            </View>
          </View>
          <GlassGroup spacing={14}>
            <GlassButton name="search" onTap={startSearch} />
            <GlassButton name="gear" onTap={onSettings} />
          </GlassGroup>
        </View>

        {!projects.length && <Empty />}

        {attention.length > 0 && !needle && <Section title="Running now">
          <Card>{attention.map(chat => <CardRow key={chat.id} icon="sparkle" iconColor={palette.accent}
            title={chat.title || 'Untitled conversation'}
            detail={[chat.project_name, chat.pending_approvals.length ? 'Needs approval' : 'Working'].filter(Boolean).join(' · ')}
            trailing={chat.pending_approvals.length
              ? <Badge text="Approve" solid icon="shield" />
              : <Badge text="Working" />}
            onTap={() => onOpenChat(chat)} />)}</Card>
        </Section>}

        {open.filter(matches).map(project => <Workspace key={project.id} session={session} project={project}
          initiallyOpen live={live} terminal={terminal} needle={needle}
          onOpenChat={onOpenChat} onTranscript={onTranscript} onNewChat={onNewChat} onTerminal={onTerminal}
          onHistory={onHistory} onMenu={onMenu} />)}

        {rest.some(matches) && <View layout={{ paddingTop: 14, paddingLeft: 6, paddingBottom: 2 }}>
          <T size={12} weight="medium" color={palette.faint}>MORE FOLDERS</T>
        </View>}
        {rest.filter(matches).map(project => <Workspace key={project.id} session={session} project={project}
          initiallyOpen={!!needle} live={live} terminal={terminal} needle={needle}
          onOpenChat={onOpenChat} onTranscript={onTranscript} onNewChat={onNewChat} onTerminal={onTerminal}
          onHistory={onHistory} onMenu={onMenu} />)}
      </ScrollViewContent>
    </ScrollView>

    {/* The dock floats over the list, in reach of a thumb. */}
    <View layout={{ position: 'absolute', left: 16, right: 16, bottom: 10, flexDirection: 'row', alignItems: 'center', gap: 10 }}>
      {searching
        ? <Appear layout={{ flex: 1 }} from={{ x: 0, y: 8 }} duration={0.35}>
          <Glass radius={24} layout={{ height: 48, flexDirection: 'row', paddingLeft: 16, paddingRight: 4, gap: 8 }}>
            <Icon name="search" size={18} color={palette.muted} />
            <TextInput ref={search} placeholder="Search workspaces and chats" layout={{ flex: 1, height: 40 }}
              onTextChanged={change => setQuery(change.text)} />
            <PillIcon name="close" color={palette.muted} onTap={endSearch} />
          </Glass>
        </Appear>
        : <>
          {terminal && fallback && <GlassButton name="terminal" size={52} onTap={() => onTerminal(fallback)} />}
          <View layout={{ flex: 1 }} />
          {fallback && <Glass radius={26} tint={palette.accent} onTap={() => onNewChat(fallback)}
            layout={{ height: 52, flexDirection: 'row', paddingHorizontal: 20, gap: 8 }}>
            <Icon name="compose" size={19} color={0xffffffff} />
            <T size={16} weight="semibold" color={0xffffffff}>New chat</T>
          </Glass>}
        </>}
    </View>
  </View>
}

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  const palette = usePalette()
  return <View layout={{ gap: 8, paddingTop: 10 }}>
    <View layout={{ paddingLeft: 6 }}><T size={13} weight="medium" color={palette.muted}>{title}</T></View>
    {children}
  </View>
}

function Empty() {
  const palette = usePalette()
  return <View layout={{ alignItems: 'center', paddingTop: 120, gap: 10, paddingHorizontal: 30 }}>
    <View layout={{ width: 64, height: 64, alignItems: 'center', justifyContent: 'center' }}
      style={{ background: palette.card, cornerRadius: 20 }}>
      <Icon name="folder" size={30} color={palette.muted} />
    </View>
    <T size={17} weight="semibold" align="center">No workspaces yet</T>
    <T size={14} color={palette.muted} align="center">Open a folder in Vibe on your computer and it shows up here.</T>
  </View>
}

/** One workspace: a header you can fold, over a card of its chats and terminals. */
function Workspace({
  session, project, initiallyOpen, live, terminal, needle,
  onOpenChat, onTranscript, onNewChat, onTerminal, onHistory, onMenu,
}: {
  session: Session; project: Project; initiallyOpen: boolean; live: Chat[]; terminal: boolean; needle: string
  onOpenChat: (chat: { id: string; project?: string }) => void
  onTranscript: (item: HistoryItem, project: string) => void
  onNewChat: (project: Project) => void
  onTerminal: (project: Project, shell?: string) => void
  onHistory: (project: Project) => void
  onMenu: (sections: MenuSection[]) => void
}) {
  const palette = usePalette()
  const { api, store } = session
  const [expanded, setExpanded] = useState(initiallyOpen)
  const shown = expanded || !!needle
  const { data: history } = useQuery<HistoryItem[]>(store, shown ? `history:${project.id}` : undefined, [`chats:${project.id}`],
    () => api.call<HistoryItem[]>('history.list', { project: project.id }))
  const { data: shells } = useQuery<Shell[]>(store, shown && terminal ? `ptys:${project.id}` : undefined, [`ptys:${project.id}`],
    () => api.call<Shell[]>('pty.list', { project: project.id }))

  const chats = useMemo(() => (history ?? [])
    .filter(item => !needle || (item.title ?? '').toLowerCase().includes(needle) || project.name.toLowerCase().includes(needle)),
  [history, needle, project.name])
  const recent = chats.slice(0, 4)
  const tree = project.kind && project.kind !== 'folder'
  const title = tree ? project.label ?? project.name : project.name
  const detail = [project.branch, tree ? project.parent : ''].filter(Boolean).join(' · ')

  const add = () => onMenu([{
    title, items: [
      { label: 'New conversation', icon: 'compose', onPick: () => onNewChat(project) },
      ...(terminal ? [{ label: 'New terminal', icon: 'terminal' as const, onPick: () => onTerminal(project, 'new') }] : []),
    ],
  }])

  const rows = [
    ...recent.map(item => {
      const running = live.find(chat => chat.id === item.id)
      return <CardRow key={`c:${item.id}`} icon="chat" title={item.title || 'Untitled conversation'}
        detail={[ago(item.updated), item.agent].filter(Boolean).join(' · ') || undefined}
        trailing={running?.pending_approvals.length ? <Badge text="Approve" solid /> : running && busy(running) ? <Pulse color={palette.accent} size={7} /> : undefined}
        onTap={() => item.kind === 'chat' ? onOpenChat({ id: item.id, project: project.id }) : onTranscript(item, project.id)} />
    }),
    ...(shells ?? []).map((shell, index) => <CardRow key={`t:${shell.id}`} icon="terminal" iconColor={0x5fd38dff}
      title={shell.title || `Terminal ${index + 1}`}
      detail={shell.running ? 'Running' : `Exited${shell.exit_code === null ? '' : ` ${shell.exit_code}`}`}
      onTap={() => onTerminal(project, shell.id)} />),
    ...(chats.length > recent.length ? [<CardRow key="all" icon="history" title={`All ${chats.length} conversations`}
      onTap={() => onHistory(project)} />] : []),
  ]

  return <View layout={{ gap: 8, paddingTop: 12 }}>
    <View layout={{ flexDirection: 'row', alignItems: 'center' }}>
      <Press onTap={() => setExpanded(!expanded)} radius={10}
        layout={{ flex: 1, flexDirection: 'row', alignItems: 'center', gap: 8, paddingLeft: 6, minHeight: 36 }}>
        <IconTile name={tree ? 'branch' : 'folder'} size={24} color={palette.accent} background={alpha(palette.accent, 0x1a)} />
        <View layout={{ flexShrink: 1 }}><T size={15} weight="semibold" color={palette.ink} lines={1}>{title}</T></View>
        {detail ? <View layout={{ flexShrink: 1 }}><T size={12} color={palette.faint} lines={1}>{detail}</T></View> : null}
        <View layout={{ flex: 1 }} />
      </Press>
      <IconButton name="plus" size={18} color={palette.muted} onTap={add} />
      <Press onTap={() => setExpanded(!expanded)} radius={10} layout={{ width: 32, alignItems: 'center' }}>
        <Icon name={shown ? 'chevronDown' : 'chevronRight'} size={14} color={palette.muted} />
      </Press>
    </View>
    {shown && <Appear from={{ x: 0, y: -6 }} duration={0.35}>
      {history === undefined && !shells
        ? <SkeletonList rows={2} />
        : rows.length
          ? <Card>{rows}</Card>
          : <Card><CardRow icon="compose" title="Start a conversation" detail="Nothing here yet" onTap={() => onNewChat(project)} /></Card>}
    </Appear>}
  </View>
}

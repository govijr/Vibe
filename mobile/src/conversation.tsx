import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { List, ScrollView, ScrollViewContent, TextInput, View, createListDataSource } from 'nitro-ui-renderer'
import type { ListItem, TextInputChange, TextInputRef } from 'nitro-ui-renderer'
import { VibeStore } from 'app-vibestore'
import type { Agent, AgentConfig, Approval, Branches, Chat, ChatDetail, Choice as ConfigChoice, ConfigKind, Project, Tool, Turn } from './host'
import { useQuery } from './store'
import { accept, chatChoices, expand, fileChoices, headings, slashChoices, tokenAt, type Choice, type Mention } from './complete'
import { Markdown } from './markdown'
import { alpha, usePalette } from './theme'
import {
  AgentAvatar, Appear, Badge, GlassPill, Header, Icon, IconTile, Pill, PillIcon, plain, Press, Pulse, T, TypingDots,
  type IconName, type MenuSection,
} from './ui'
import { type Session, type Picks, message, busy } from './session'
import { useIndex, useHistory, chatKey, loadChat } from './queries'
const lists: Record<ConfigKind, 'models' | 'efforts' | 'modes'> = { model: 'models', effort: 'efforts', mode: 'modes' }

/** Prompts a new conversation can start from, one tap away. */
const starters: [IconName, string, string][] = [
  ['book', 'Explain this codebase', 'Give me a tour of this project: its structure, the main pieces and how they fit together.'],
  ['lightning', 'Find and fix a bug', 'Look for a likely bug in this project, explain what goes wrong, and fix it.'],
  ['listCheck', 'Write tests', 'Add tests for the most important code in this project that has none, and run them.'],
  ['diff', 'Review my changes', 'Review my uncommitted changes. Point out bugs, risky spots and anything worth improving.'],
]

type Rows = {
  earlier: { count: number }
  turn: { turn: Turn; live: boolean; open: boolean; agent: string }
  approval: { ask: Approval }
  error: { text: string }
  reopen: { status: string }
  end: { tick: number }
}

export function Conversation({
  session, project, chatId, onChat, agents, agent, onAgent, picks, onPick, projects, onOpenProject, onMenu, onAsk,
  queued, onAction, onError, onHome, onNew, waiting,
}: {
  session: Session; project: Project; chatId?: string; onChat: (id: string) => void
  agents: Agent[]; agent?: Agent; onAgent: (agent: Agent) => void
  picks: Picks; onPick: (agent: string, kind: ConfigKind, value: string) => void
  projects: Project[]; onOpenProject: (id: string) => void
  onMenu: (sections: MenuSection[]) => void
  onAsk: (title: string, placeholder: string, action: string, onSubmit: (text: string) => void) => void
  queued: Map<string, { text: string; skills: string[]; chats: string[] }>
  onAction: (name: string) => void; onError: (error: string) => void
  onHome: () => void; onNew: () => void; waiting: boolean
}) {
  const palette = usePalette()
  const { api, store } = session
  const [sending, setSending] = useState(false)
  const composer = useRef<ComposerHandle>(null)

  const { data: chat } = useQuery<ChatDetail>(store, chatId && chatKey(chatId), [`chat:${chatId}`],
    previous => loadChat(api, project.id, chatId!, previous))
  const current = chat?.id === chatId ? chat : undefined
  const working = busy(current)

  // A new conversation's agent starts as soon as the composer shows, so its
  // models, reasoning levels and modes are there to pick before sending.
  const [warmId, setWarmId] = useState<string>()
  useEffect(() => {
    if (chatId || !agent) return
    let live = true
    const own = picks[agent.id] ?? {}
    api.mutate<{ id: string }>('chat.warm', { project: project.id, agent: agent.id, ...own })
      .then(reply => { if (live) setWarmId(reply.id) })
      .catch(() => { /* an older host: the conversation starts on send */ })
    return () => { live = false }
    // Picks change the warm session through chat.config, not a new one.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [api, project.id, chatId, agent?.id])
  const { data: warmChat } = useQuery<ChatDetail>(store, !chatId && warmId ? chatKey(warmId) : undefined, [`chat:${warmId}`],
    previous => loadChat(api, project.id, warmId!, previous))
  const warm = !chatId && warmChat?.id === warmId ? warmChat : undefined

  const mutate = useCallback((method: string, args: Record<string, unknown> = {}) =>
    api.mutate<{ id: string }>(method, { project: project.id, id: chatId, ...args }), [api, project.id, chatId])

  // A new conversation's first message goes once the agent is ready.
  useEffect(() => {
    if (!chatId || !current || current.status !== 'ready') return
    const first = queued.get(chatId)
    if (!first) return
    queued.delete(chatId)
    mutate('chat.send', first).catch(error => onError(message(error)))
  }, [chatId, current, mutate, onError, queued])

  async function send(text: string, skills: string[], chats: string[]) {
    if (sending) return false
    setSending(true)
    onError('')
    try {
      if (!chatId) {
        if (!agent) throw new Error('Install an agent on your computer first.')
        const id = warmId ?? (await api.mutate<{ id: string }>('chat.start', {
          project: project.id, agent: agent.id, model: chosen('model'), effort: chosen('effort'), mode: chosen('mode'),
        })).id
        if (warm?.status === 'ready') {
          await api.mutate('chat.send', { project: project.id, id, text, skills, chats })
          store.update<ChatDetail>(chatKey(id), value => value && {
            ...value, status: 'working', turns: [...value.turns, { prompt: text }],
          })
        } else {
          // Sent once the agent is ready; show it at once all the same.
          queued.set(id, { text, skills, chats })
          store.update<ChatDetail>(chatKey(id), value => value && { ...value, turns: [...value.turns, { prompt: text }] })
        }
        onChat(id)
      } else {
        await mutate('chat.send', { text, skills, chats })
        // Show the prompt at once; the change feed brings the reply.
        store.update<ChatDetail>(chatKey(chatId), value => value && {
          ...value, status: 'working', turns: [...value.turns, { prompt: text }],
        })
      }
      return true
    } catch (error) {
      onError(message(error))
      return false
    } finally {
      setSending(false)
    }
  }

  async function act(method: string, args: Record<string, unknown> = {}) {
    onError('')
    try { await mutate(method, args) } catch (error) { onError(message(error)) }
  }

  // The list follows the newest message until the reader scrolls; loading
  // older turns holds the view on the turn that was first.
  const [anchorOverride, setAnchorOverride] = useState<{ type: 'turn'; key: string; alignment: number }>()
  async function earlier() {
    if (!chatId || !current || current.offset === 0) return
    const start = Math.max(0, current.offset - 20)
    try {
      const older = await api.call<ChatDetail>('chat.get', { project: project.id, id: chatId, from: start })
      setAnchorOverride({ type: 'turn', key: String(current.offset), alignment: 0 })
      store.update<ChatDetail>(chatKey(chatId), value => value && {
        ...value, offset: start, turns: [...older.turns.slice(0, value.offset - start), ...value.turns],
      })
    } catch (error) { onError(message(error)) }
  }

  const agentName = chatId ? (agents.find(item => item.id === current?.agent)?.name ?? current?.agent ?? 'Agent') : agent?.name ?? 'No agent'

  // A conversation's own choices; for a new one, the agent's last known
  // choices with this phone's picks on top, sent with chat.start.
  const config: AgentConfig | undefined = (chatId ? current?.config : warm?.config ?? agent?.config) ?? undefined
  const options = (kind: ConfigKind): ConfigChoice[] => config?.[lists[kind]] ?? []
  function chosen(kind: ConfigKind): string | undefined {
    const own = chatId ? undefined : agent && picks[agent.id]?.[kind]
    if (own && options(kind).some(choice => choice.id === own)) return own
    return config?.[kind] ?? undefined
  }
  const nameOf = (kind: ConfigKind) => {
    const value = chosen(kind)
    return value ? options(kind).find(choice => choice.id === value)?.name ?? value : undefined
  }
  async function choose(kind: ConfigKind, value: string) {
    if (!chatId && agent) onPick(agent.id, kind, value)
    const id = chatId ?? (warm?.status === 'ready' ? warmId : undefined)
    if (!id) return
    onError('')
    store.update<ChatDetail>(chatKey(id), old => old && { ...old, config: { ...old.config, [kind]: value } })
    try { await api.mutate('chat.config', { project: project.id, id, kind, value }) } catch (error) {
      onError(message(error))
      void store.load(chatKey(id)).catch(() => {})
    }
  }
  const section = (kind: ConfigKind, title: string, icon?: IconName): MenuSection | undefined => options(kind).length ? {
    title, items: options(kind).map(choice => ({
      label: choice.name, detail: choice.description ?? choice.group ?? undefined, checked: choice.id === chosen(kind), icon,
      onPick: () => void choose(kind, choice.id),
    })),
  } : undefined
  const starting = !chatId && (!warm || busy(warm))
  const modelMenu = () => onMenu([
    !chatId && agents.length > 1 ? {
      title: 'Agent', items: agents.map(item => ({ label: item.name, icon: 'sparkle' as const, checked: item.id === agent?.id, onPick: () => onAgent(item) })),
    } : undefined,
    section('model', 'Model') ?? (starting ? { title: 'Model', items: [{ label: `Starting ${agentName}…`, onPick: () => {} }] } : undefined),
    section('effort', 'Reasoning'),
  ].filter((value): value is MenuSection => !!value))
  const modeMenu = () => {
    const modes = section('mode', 'Permissions')
    if (modes) onMenu([modes])
  }

  // The branch picker, as the desktop's composer has.
  const { data: branches, refresh: refreshBranches } = useQuery<Branches>(store, `git:${project.id}`, [`git:${project.id}`],
    () => api.call<Branches>('git.branches', { project: project.id }))
  async function git(method: string, args: Record<string, unknown>) {
    onError('')
    try {
      const reply = await api.mutate<{ project?: string }>(method, { project: project.id, ...args })
      if (reply.project) onOpenProject(reply.project)
      else void refreshBranches().catch(() => {})
    } catch (error) { onError(message(error)) }
  }
  const branchMenu = () => {
    if (!branches) {
      api.call<Branches>('git.branches', { project: project.id })
        .then(() => void refreshBranches().catch(() => {}))
        .catch(error => onError(message(error)))
      return
    }
    void refreshBranches().catch(() => {})
    onMenu([
      {
        items: [
          { label: 'New branch', icon: 'branch', onPick: () => onAsk('New branch', 'feature/name', 'Create',
            name => void git('git.switch', { branch: name, create: true })) },
          { label: 'New worktree', icon: 'plus', detail: 'A separate folder on its own branch', onPick: () => onAsk('New worktree', 'feature/name', 'Create',
            name => void git('git.worktree', { branch: name, create: true })) },
        ],
      },
      {
        title: 'Branches', items: branches.branches.map(branch => ({
          label: branch.name, checked: branch.current, icon: 'branch' as const,
          detail: branch.worktree ? `Worktree · ${branch.worktree.split('/').slice(-2).join('/')}` : undefined,
          onPick: () => {
            if (branch.current) return
            if (!branch.worktree) return void git('git.switch', { branch: branch.name })
            // Already checked out in a worktree: open that one.
            const open = projects.find(item => item.branch === branch.name && item.id !== project.id)
            if (open) onOpenProject(open.id)
            else onError(`${branch.name} is checked out in ${branch.worktree}. Open it from Projects.`)
          },
        })),
      },
    ])
  }

  const tools = () => onMenu([
    {
      title: project.name, items: [
        { label: 'Files', icon: 'folder', detail: 'Browse and read the project', onPick: () => onAction('files') },
        { label: 'Changes', icon: 'diff', detail: branches?.dirty ? `${branches.dirty} changed file${branches.dirty === 1 ? '' : 's'}` : 'Uncommitted work', onPick: () => onAction('changes') },
        { label: 'Terminal', icon: 'terminal', onPick: () => onAction('terminal') },
        { label: 'Previews', icon: 'globe', detail: 'Apps shared from your computer', onPick: () => onAction('browser') },
      ],
    },
    {
      items: [
        { label: branches?.current ?? 'Branch', icon: 'branch', detail: 'Switch or create a branch', onPick: branchMenu },
        { label: 'All conversations', icon: 'history', onPick: () => onAction('history') },
        ...(working ? [{ label: 'Stop the agent', icon: 'stop' as const, danger: true, onPick: () => void act('chat.stop') }] : []),
        ...(current && current.session && (current.status === 'archived' || current.status === 'failed')
          ? [{ label: 'Reopen session', icon: 'refresh' as const, onPick: () => void act('chat.reopen') }] : []),
      ],
    },
  ])

  const status = current ? statusLabel(current) : starting && warmId ? `Starting ${agentName}…` : ''
  const title = chatId ? current?.title || (current ? 'New conversation' : 'Loading…') : 'New conversation'
  const subtitle = status || [project.label ?? project.name, branches?.current ?? project.branch].filter(Boolean).join(' · ')

  const header = <Header title={title} subtitle={subtitle} onBack={onHome} onTitle={tools}
    trailing={<GlassPill>
      <PillIcon name="history" onTap={() => onAction('history')} color={waiting ? palette.accent : undefined} />
      <PillIcon name="compose" onTap={onNew} />
    </GlassPill>} />

  const dock = <Composer ref={composer} session={session} project={project} chat={current}
    placeholder={chatId ? 'Reply…' : `Ask ${agentName} anything`}
    model={nameOf('model') ?? (starting ? 'Starting…' : 'Model')} mode={options('mode').length ? nameOf('mode') ?? 'Mode' : undefined}
    working={working} sending={sending}
    onModel={modelMenu} onMode={modeMenu} onStop={() => void act('chat.stop')} onTools={tools}
    onSend={send} onAction={onAction} />

  if (!chatId) return <View layout={{ flex: 1 }}>
    {header}
    <ScrollView layout={{ flex: 1 }} showsVerticalScrollIndicator={false}>
      <ScrollViewContent layout={{ paddingHorizontal: 20, paddingTop: 40, paddingBottom: 24, gap: 26 }}>
        <Appear layout={{ alignItems: 'center', gap: 14 }} from={{ x: 0, y: 14 }}>
          <AgentAvatar size={58} />
          <T size={26} weight="bold" align="center">{agent ? `What should ${agent.name} do?` : 'No agent yet'}</T>
          <View layout={{ flexDirection: 'row', flexWrap: 'wrap', justifyContent: 'center', gap: 8 }}>
            <ContextChip icon="folder" label={project.label ?? project.name} onTap={() => onAction('projects')} />
            {branches?.repo !== false && <ContextChip icon="branch" label={branches ? branches.current ?? 'detached' : 'branch'} onTap={branchMenu} chevron />}
          </View>
          {!agent && <T size={14} color={palette.muted} align="center">Install an agent like Claude Code or Codex on your computer to start.</T>}
        </Appear>
        {agent && <View layout={{ flexDirection: 'row', flexWrap: 'wrap', justifyContent: 'space-between', rowGap: 10 }}>
          {starters.map(([icon, label, prompt], index) => <Appear key={label} delay={0.06 * index + 0.08} layout={{ width: '48.5%' }}>
            <Press onTap={() => composer.current?.fill(prompt)} radius={20} background={palette.card} shrink={0.97}
              layout={{ padding: 14, gap: 10, minHeight: 104, justifyContent: 'flex-start' }}>
              <IconTile name={icon} size={30} color={palette.accent} background={alpha(palette.accent, 0x1c)} />
              <T size={14} weight="medium" lines={2}>{label}</T>
            </Press>
          </Appear>)}
        </View>}
      </ScrollViewContent>
    </ScrollView>
    {dock}
  </View>

  return <View layout={{ flex: 1 }}>
    {header}
    <Transcript chat={current} working={working} agentName={agentName} anchorOverride={anchorOverride}
      onEarlier={() => void earlier()} onApprove={(ask, option) => void act('chat.approve', { approval: ask.id, option, turn: ask.turn, item: ask.item })}
      onReopen={() => void act('chat.reopen')} onResetAnchor={() => setAnchorOverride(undefined)} />
    {dock}
  </View>
}

function ContextChip({ icon, label, onTap, chevron }: { icon: IconName; label: string; onTap: () => void; chevron?: boolean }) {
  const palette = usePalette()
  return <Press onTap={onTap} radius={16} background={palette.card}
    layout={{ flexDirection: 'row', alignItems: 'center', gap: 6, minHeight: 32, height: 32, paddingHorizontal: 12, maxWidth: 200 }}>
    <Icon name={icon} size={14} color={palette.muted} />
    <View layout={{ flexShrink: 1 }}><T size={13} weight="medium" color={palette.body} lines={1}>{label}</T></View>
    {chevron ? <Icon name="chevronDown" size={11} color={palette.muted} /> : null}
  </Press>
}

/**
 * The conversation as a native, recycling list that opens on the newest
 * message and follows it while the agent writes, until the reader scrolls.
 */
function Transcript({ chat, working, agentName, anchorOverride, onEarlier, onApprove, onReopen, onResetAnchor }: {
  chat?: ChatDetail; working: boolean; agentName: string
  anchorOverride?: { type: 'turn'; key: string; alignment: number }
  onEarlier: () => void; onApprove: (ask: Approval, option: string) => void; onReopen: () => void; onResetAnchor: () => void
}) {
  const palette = usePalette()
  // Which turns have their steps open, kept here because list cells are recycled.
  const [opened, setOpened] = useState<Set<number>>(() => new Set())
  const handlers = useRef({ onEarlier, onApprove, onReopen, toggle: (index: number) => {} })
  handlers.current = {
    onEarlier, onApprove, onReopen,
    toggle: index => setOpened(old => {
      const next = new Set(old)
      if (next.has(index)) next.delete(index)
      else next.add(index)
      return next
    }),
  }

  // Rows rebind only when what they show changed: earlier turns keep their
  // identity across updates, so streaming redraws just the last one.
  const source = useMemo(() => createListDataSource<Rows>({
    isContentEqualByType: {
      earlier: (a, b) => a.data.count === b.data.count,
      turn: (a, b) => a.data.turn === b.data.turn && a.data.live === b.data.live && a.data.open === b.data.open && a.data.agent === b.data.agent,
      approval: (a, b) => a.data.ask.id === b.data.ask.id && a.data.ask.title === b.data.ask.title,
      error: (a, b) => a.data.text === b.data.text,
      reopen: (a, b) => a.data.status === b.data.status,
      end: () => true,
    },
  }), [])
  const turns = useMemo(() => chat?.turns ?? [], [chat?.turns])
  const first = chat?.offset ?? 0
  const approvals = useMemo(() => chat?.pending_approvals ?? [], [chat?.pending_approvals])

  // A new message (or approval) brings the list back to the bottom.
  const count = turns.length + first
  const endKey = `end:${count}:${approvals.length}`
  const resetRef = useRef(onResetAnchor)
  resetRef.current = onResetAnchor
  useEffect(() => { resetRef.current() }, [count, approvals.length])

  useEffect(() => {
    const items: ListItem<Rows>[] = []
    if (first > 0) items.push({ type: 'earlier', key: 'earlier', data: { count: first } })
    turns.forEach((turn, index) => {
      const at = first + index
      items.push({ type: 'turn', key: String(at), data: { turn, live: working && index === turns.length - 1, open: opened.has(at), agent: agentName } })
    })
    if (chat?.error) items.push({ type: 'error', key: 'error', data: { text: chat.error } })
    approvals.forEach(ask => items.push({ type: 'approval', key: ask.id, data: { ask } }))
    if (chat && (chat.status === 'archived' || chat.status === 'failed') && chat.session)
      items.push({ type: 'reopen', key: 'reopen', data: { status: chat.status } })
    items.push({ type: 'end', key: endKey, data: { tick: 0 } })
    source.replaceData(items)
  }, [source, turns, first, working, opened, agentName, chat?.error, chat?.status, chat?.session, approvals, endKey])

  const renderers = useMemo(() => ({
    earlier: ({ item }: { item: ListItem<Rows, 'earlier'> }) => <View layout={{ alignItems: 'center', paddingVertical: 8 }}>
      <Pill icon="chevronUp" title={`Earlier messages · ${item.data.count}`} onTap={() => handlers.current.onEarlier()} />
    </View>,
    turn: ({ item }: { item: ListItem<Rows, 'turn'> }) => <TurnView turn={item.data.turn} live={item.data.live} open={item.data.open}
      agent={item.data.agent} onToggle={() => handlers.current.toggle(Number(item.key))} />,
    approval: ({ item }: { item: ListItem<Rows, 'approval'> }) => <View layout={{ paddingHorizontal: 16, paddingVertical: 8 }}>
      <ApprovalCard ask={item.data.ask} onChoose={option => handlers.current.onApprove(item.data.ask, option)} />
    </View>,
    error: ({ item }: { item: ListItem<Rows, 'error'> }) => <View layout={{ paddingHorizontal: 16, paddingVertical: 8 }}>
      <Notice icon="xCircle" tone="danger" text={item.data.text} />
    </View>,
    reopen: ({ item }: { item: ListItem<Rows, 'reopen'> }) => <View layout={{ paddingHorizontal: 16, paddingVertical: 8 }}>
      <Notice icon="refresh" tone="muted" text={item.data.status === 'failed' ? 'The agent stopped unexpectedly.' : 'This session was closed.'}
        action="Reopen" onAction={() => handlers.current.onReopen()} />
    </View>,
    end: () => <View layout={{ height: 12 }} />,
  }), [])

  if (!chat) return <View layout={{ flex: 1, paddingHorizontal: 18, paddingTop: 24, gap: 18 }}>
    <View layout={{ alignSelf: 'flex-end', width: '62%', height: 44 }} style={{ background: palette.card, cornerRadius: 20 }} />
    <View layout={{ flexDirection: 'row', gap: 10, alignItems: 'center' }}>
      <AgentAvatar size={24} /><TypingDots />
    </View>
  </View>

  if (!turns.length && !approvals.length && !working) return <View layout={{ flex: 1, alignItems: 'center', justifyContent: 'center', gap: 12 }}>
    <AgentAvatar size={44} />
    <T size={15} color={palette.muted}>{busy(chat) ? `Starting ${agentName}…` : 'Say hello to start.'}</T>
  </View>

  return <List dataSource={source} renderers={renderers} estimatedItemSize={220}
    anchorItem={anchorOverride ?? { type: 'end', key: endKey, alignment: 1 }}
    contentPadding={{ top: 6, bottom: 6 }} layout={{ flex: 1 }} />
}

/** A tinted strip for errors and closed sessions. */
function Notice({ icon, tone, text, action, onAction }: {
  icon: IconName; tone: 'danger' | 'muted'; text: string; action?: string; onAction?: () => void
}) {
  const palette = usePalette()
  const color = tone === 'danger' ? palette.danger : palette.muted
  return <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 10, padding: 14 }}
    style={{ background: tone === 'danger' ? alpha(palette.danger, 0x14) : palette.card, cornerRadius: 16 }}>
    <Icon name={icon} size={18} color={color} />
    <View layout={{ flex: 1 }}><T size={14} color={tone === 'danger' ? palette.danger : palette.body}>{text}</T></View>
    {action && onAction ? <Pill title={action} onTap={onAction} /> : null}
  </View>
}

export function statusLabel(chat: Chat) {
  if (chat.pending_approvals.length) return 'Needs your approval'
  switch (chat.status) {
    case 'starting': case 'opening': case 'loading': return 'Starting…'
    case 'working': return 'Working…'
    case 'ready': return ''
    default: return chat.status[0]!.toUpperCase() + chat.status.slice(1)
  }
}

const toolIcon = (tool: Tool): IconName => tool.status === 'completed' ? 'checkCircle' : tool.status === 'failed' ? 'xCircle' : 'dotCircle'

/**
 * One exchange: the prompt as the reader's bubble, then the agent's answer
 * under its mark, with its plan and the steps it took in tidy cards.
 */
export const TurnView = memo(function TurnView({ turn, live, open, agent, onToggle }: {
  turn: Turn; live: boolean; open: boolean; agent: string; onToggle: () => void
}) {
  const palette = usePalette()
  const tools = turn.tools ?? []
  const plan = turn.plan ?? []
  const steps = tools.length + (turn.thought ? 1 : 0)
  const running = [...tools].reverse().find(tool => tool.status !== 'completed' && tool.status !== 'failed')
  const latest = running ?? tools[tools.length - 1]
  const failed = tools.filter(tool => tool.status === 'failed').length
  const done = plan.filter(entry => entry.status === 'completed').length
  return <View layout={{ paddingHorizontal: 16, paddingVertical: 10, gap: 14 }}>
    {turn.prompt ? <View layout={{ alignItems: 'flex-end', paddingLeft: 44 }}>
      <View layout={{ paddingHorizontal: 15, paddingVertical: 10 }}
        style={{ background: alpha(palette.accent, palette.dark ? 0x30 : 0x1a), cornerRadius: 22, cornerCurve: 'continuous' }}>
        <T size={16} color={palette.ink}>{turn.prompt}</T>
      </View>
    </View> : null}

    <View layout={{ gap: 12 }}>
      <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 9 }}>
        <AgentAvatar size={24} />
        <T size={14} weight="semibold">{agent}</T>
        {live ? <Badge text="Working" tone="accent" /> : null}
      </View>

      {plan.length > 0 && <View layout={{ padding: 14, gap: 10 }} style={{ background: palette.card, cornerRadius: 18, cornerCurve: 'continuous' }}>
        <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 8 }}>
          <Icon name="listCheck" size={16} color={palette.purple} />
          <T size={14} weight="semibold">Plan</T>
          <View layout={{ flex: 1 }} />
          <T size={12} weight="medium" color={palette.muted}>{`${done} of ${plan.length}`}</T>
        </View>
        <View layout={{ height: 4 }} style={{ background: palette.hover, cornerRadius: 2 }}>
          <View layout={{ height: 4, width: `${Math.round((done / plan.length) * 100)}%` }} style={{ background: palette.ok, cornerRadius: 2 }} />
        </View>
        {plan.map((entry, index) => <View key={index} layout={{ flexDirection: 'row', gap: 10, alignItems: 'flex-start' }}>
          <View layout={{ paddingTop: 2 }}>
            {entry.status === 'in_progress' && live
              ? <View layout={{ width: 16, height: 16, alignItems: 'center', justifyContent: 'center' }}><Pulse color={palette.accent} size={8} /></View>
              : <Icon name={entry.status === 'completed' ? 'checkCircle' : entry.status === 'in_progress' ? 'dotCircle' : 'circle'} size={16}
                color={entry.status === 'completed' ? palette.ok : entry.status === 'in_progress' ? palette.accent : palette.faint} />}
          </View>
          <View layout={{ flex: 1 }}>
            <T size={14} color={entry.status === 'completed' ? palette.muted : palette.body}>{entry.content}</T>
          </View>
        </View>)}
      </View>}

      {steps > 0 && <View style={{ background: palette.card, cornerRadius: 18, cornerCurve: 'continuous' }}>
        <Press onTap={onToggle} radius={18} shrink={1}
          layout={{ flexDirection: 'row', alignItems: 'center', gap: 10, paddingHorizontal: 12, minHeight: 48 }}>
          <IconTile name="tool" size={26} color={palette.purple} background={alpha(palette.purple, 0x1f)} />
          <View layout={{ flex: 1, gap: 1 }}>
            <T size={14} weight="medium" lines={1}>{live && latest?.title ? latest.title : `${steps} step${steps === 1 ? '' : 's'}`}</T>
            {!live && latest?.title ? <T size={12} color={palette.muted} lines={1}>{latest.title}</T> : null}
          </View>
          {live ? <TypingDots color={palette.accent} /> : failed ? <Badge text={`${failed} failed`} tone="danger" /> : null}
          <Icon name={open ? 'chevronUp' : 'chevronDown'} size={13} color={palette.muted} />
        </Press>
        {open && <View layout={{ paddingHorizontal: 14, paddingBottom: 12, gap: 0 }}>
          {turn.thought ? <View layout={{ flexDirection: 'row', gap: 10, paddingVertical: 6 }}>
            <Icon name="brain" size={16} color={palette.muted} />
            <View layout={{ flex: 1 }}><T size={13} color={palette.muted}>{turn.thought.trim()}</T></View>
          </View> : null}
          {tools.map((tool, index) => <View key={tool.id ?? index} layout={{ flexDirection: 'row', gap: 10 }}>
            <View layout={{ alignItems: 'center', width: 16 }}>
              <View layout={{ paddingTop: 7 }}>
                <Icon name={toolIcon(tool)} size={16}
                  color={tool.status === 'completed' ? palette.ok : tool.status === 'failed' ? palette.danger : palette.accent} />
              </View>
              {index < tools.length - 1 && <View layout={{ width: 1.5, flex: 1, marginTop: 3 }} style={{ background: palette.line }} />}
            </View>
            <View layout={{ flex: 1, paddingVertical: 6 }}>
              <T size={13} color={tool.status === 'failed' ? palette.danger : palette.body} lines={3}>{tool.title ?? 'Tool'}</T>
            </View>
          </View>)}
        </View>}
      </View>}

      {turn.text ? <Markdown text={turn.text.trim()} />
        : live && !steps && !plan.length ? <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 10, height: 24 }}>
          <TypingDots color={palette.accent} /><T size={14} color={palette.muted}>Thinking…</T>
        </View> : null}
    </View>
  </View>
})

function ApprovalCard({ ask, onChoose }: { ask: Approval; onChoose: (option: string) => void }) {
  const palette = usePalette()
  const [chosen, setChosen] = useState<string>()
  return <Appear>
    <View layout={{ padding: 16, gap: 14, borderWidth: 1 }}
      style={{ background: alpha(palette.accent, 0x10), borderColor: alpha(palette.accent, 0x55), cornerRadius: 22, cornerCurve: 'continuous' }}>
      <View layout={{ flexDirection: 'row', gap: 10, alignItems: 'center' }}>
        <IconTile name="shield" size={30} color={0xffffffff} background={palette.accent} />
        <View layout={{ flex: 1 }}>
          <T size={15} weight="semibold">Permission needed</T>
          <T size={12} color={palette.muted}>The agent is waiting for you</T>
        </View>
        <Pulse color={palette.accent} />
      </View>
      <View layout={{ padding: 12 }} style={{ background: palette.bg, cornerRadius: 14 }}>
        <T size={14} color={palette.ink}>{ask.title}</T>
      </View>
      <View layout={{ gap: 8 }}>
        {ask.options.map((option, index) => <Pill key={option.id} large grow={false}
          title={chosen === option.id ? 'Sending…' : option.label} primary={index === 0}
          danger={index > 0 && /deny|reject|no\b|cancel/i.test(option.label)}
          onTap={() => { if (chosen) return; setChosen(option.id); onChoose(option.id) }} />)}
      </View>
    </View>
  </Appear>
}

export interface ComposerHandle { fill: (text: string) => void }

/**
 * The prompt box: a rounded card docked above the keyboard, with the model and
 * mode one tap away and `@` / `/` suggestions floating above it.
 */
const Composer = function Composer({ ref, session, project, chat, placeholder, model, mode, working, sending,
  onModel, onMode, onStop, onTools, onSend, onAction }: {
  ref?: React.Ref<ComposerHandle>
  session: Session; project: Project; chat?: ChatDetail; placeholder: string
  model: string; mode?: string; working: boolean; sending: boolean
  onModel: () => void; onMode: () => void; onStop: () => void; onTools: () => void
  onSend: (text: string, skills: string[], chats: string[]) => Promise<boolean>
  onAction: (name: string) => void
}) {
  const palette = usePalette()
  const input = useRef<TextInputRef>(null)
  const [text, setText] = useState('')
  const [cursor, setCursor] = useState(0)
  const [fileTokens, setFileTokens] = useState<string[]>([])
  const mentions = useRef<Mention[]>([])
  const token = useMemo(() => tokenAt(text, cursor), [text, cursor])
  // Load the index and past chats as soon as the composer is used.
  const { data: index } = useIndex(session, token ? project.id : undefined)
  const { data: history } = useHistory(session, token?.trigger === 'file' ? project.id : undefined)

  const setAll = (next: string, caret = next.length) => {
    input.current?.setText(next)
    setText(next)
    setCursor(caret)
  }
  if (ref) {
    const handle: ComposerHandle = {
      fill: value => { setAll(value); input.current?.focus() },
    }
    if (typeof ref === 'function') ref(handle)
    else (ref as React.MutableRefObject<ComposerHandle | null>).current = handle
  }

  const choices: Choice[] = useMemo(() => {
    if (!token) return []
    const query = text.slice(token.start + 1, cursor)
    if (token.trigger === 'slash') return slashChoices(chat?.commands ?? [], index, query)
    // The phone's list scrolls, so it offers more than the desktop's popover.
    return [...fileChoices(index?.files ?? [], query, { files: 40, folders: 8 }), ...chatChoices(history ?? [], query, chat?.session)]
  }, [token, text, cursor, chat?.commands, chat?.session, index, history])

  const changed = (change: TextInputChange) => {
    setText(change.text)
    setCursor(change.selectedTextRange?.end ?? change.text.length)
  }

  useEffect(() => {
    // Native layout settles after the selection event.
    const timer = setTimeout(() => {
      try { VibeStore.highlightFiles(JSON.stringify(fileTokens.filter(token => text.includes(token)))) } catch { /* older native build */ }
    }, 20)
    return () => clearTimeout(timer)
  }, [text, fileTokens])

  function pick(choice: Choice) {
    if (!token) return
    if (choice.kind === 'action') {
      setAll(accept(text, token, choice).text)
      onAction(choice.insert)
      return
    }
    const result = accept(text, token, choice)
    if (choice.kind === 'file' || choice.kind === 'folder') {
      const fileToken = `@${choice.insert}${choice.kind === 'folder' ? '/' : ''}`
      setFileTokens(old => [...old.filter(item => result.text.includes(item)), fileToken])
    }
    if (result.mention) mentions.current.push(result.mention)
    const caretOffset = result.text.length - text.slice(token.end).replace(/^\s+/, '').length
    input.current?.setText(result.text)
    try { VibeStore.moveCaret(caretOffset) } catch { /* An older native build preserves its selection. */ }
    setText(result.text)
    setCursor(caretOffset)
  }

  /** Types a trigger at the caret, so `@` and `/` are a tap away. */
  function insert(trigger: string) {
    const before = text.slice(0, cursor)
    const glue = before && !/\s$/.test(before) ? ' ' : ''
    const next = before + glue + trigger + text.slice(cursor)
    setAll(next, before.length + glue.length + trigger.length)
    input.current?.focus()
    try { VibeStore.moveCaret(before.length + glue.length + trigger.length) } catch { /* older native build */ }
  }

  async function submit() {
    const typed = plain(text).trim()
    if (!typed || sending) return
    const { text: prompt, skills, chats } = expand(typed, mentions.current)
    if (await onSend(prompt, skills, chats)) {
      mentions.current = []
      setFileTokens([])
      setAll('', 0)
    }
  }

  const hasText = text.trim().length > 0

  const ROW = 46, HEAD = 30, PAD = 6
  let heading = ''
  let groups = 0
  const rows = choices.map((choice, position) => {
    const group = headings[choice.kind === 'folder' ? 'file' : choice.kind]
    const title = group !== heading ? (heading = group) : ''
    if (title) groups++
    const icon: IconName = choice.kind === 'folder' ? 'folder' : choice.kind === 'file' ? 'file' : choice.kind === 'chat' ? 'history'
      : choice.kind === 'skill' ? 'sparkle' : choice.kind === 'action' ? 'lightning' : 'command'
    return <View key={`${choice.kind}:${choice.insert}:${position}`}>
      {title ? <View layout={{ height: HEAD, justifyContent: 'flex-end', paddingHorizontal: 14, paddingBottom: 5 }}>
        <T size={11} weight="semibold" color={palette.muted}>{title.toUpperCase()}</T>
      </View> : null}
      <Press onTap={() => pick(choice)} radius={12} shrink={1}
        layout={{ flexDirection: 'row', alignItems: 'center', gap: 10, height: ROW, minHeight: ROW, paddingHorizontal: 10, marginHorizontal: 4 }}>
        <IconTile name={icon} size={28} color={choice.kind === 'folder' ? palette.accent : palette.body} />
        <View layout={{ flexShrink: 0, maxWidth: '62%' }}><T size={15} weight="medium" lines={1} color={palette.ink}>{choice.label}</T></View>
        <View layout={{ flex: 1 }}>{choice.detail ? <T size={13} lines={1} color={palette.muted}>{choice.detail}</T> : null}</View>
      </Press>
    </View>
  })
  const menuHeight = Math.min(ROW * 5.5 + HEAD, PAD * 2 + choices.length * ROW + groups * HEAD)
  const menu = !token ? null
    : <Appear from={{ x: 0, y: 8 }} duration={0.3}>
      {choices.length === 0
        ? <View layout={{ paddingHorizontal: 16, height: ROW, justifyContent: 'center' }}
          style={{ background: palette.dark ? palette.card : palette.bg, cornerRadius: 18, boxShadow: [{ offsetX: 0, offsetY: 4, blurRadius: 20, color: 0x0000001f }] }}>
          <T size={13} color={palette.muted}>{(token.trigger === 'file' ? index : index ?? chat?.commands) ? 'No matches' : 'Loading…'}</T>
        </View>
        : <View layout={{ height: menuHeight }}
          style={{ background: palette.dark ? palette.card : palette.bg, cornerRadius: 20, boxShadow: [{ offsetX: 0, offsetY: 4, blurRadius: 24, color: 0x00000026 }] }}>
          <ScrollView layout={{ flex: 1 }} showsVerticalScrollIndicator={false}>
            <ScrollViewContent layout={{ paddingVertical: PAD }}>{rows}</ScrollViewContent>
          </ScrollView>
        </View>}
    </Appear>

  const chip = (icon: IconName, label: string, onTap: () => void) => <Press onTap={onTap} radius={15}
    layout={{ flexDirection: 'row', alignItems: 'center', gap: 5, minHeight: 32, height: 32, paddingHorizontal: 9, maxWidth: 150 }}>
    <Icon name={icon} size={14} color={palette.muted} />
    <View layout={{ flexShrink: 1 }}><T size={13} weight="medium" color={palette.body} lines={1}>{label}</T></View>
    <Icon name="chevronDown" size={10} color={palette.muted} />
  </Press>

  return <View layout={{ paddingHorizontal: 10, paddingTop: 6, paddingBottom: 8, gap: 8 }}>
    {menu}
    <View layout={{ paddingLeft: 6, paddingRight: 6, paddingTop: 6, paddingBottom: 6, borderWidth: 1, gap: 2 }}
      style={{
        background: palette.dark ? palette.card : palette.bg, borderColor: palette.line, cornerRadius: 26, cornerCurve: 'continuous',
        boxShadow: [{ offsetX: 0, offsetY: 2, blurRadius: 16, color: palette.dark ? 0x00000066 : 0x0000000f }],
      }}>
      <TextInput ref={input} multiline placeholder={placeholder}
        layout={{ minHeight: 40, maxHeight: 170, paddingVertical: 8, paddingHorizontal: 10 }}
        onTextChanged={changed} onSelectionChanged={changed} />
      <View layout={{ flexDirection: 'row', alignItems: 'center', gap: 2 }}>
        <Press onTap={onTools} radius={18} layout={{ width: 36, minHeight: 36, height: 36, alignItems: 'center' }} background={palette.hover}>
          <Icon name="plus" size={18} color={palette.body} />
        </Press>
        <Press onTap={() => insert('@')} radius={18} layout={{ width: 34, minHeight: 36, alignItems: 'center' }}>
          <T size={17} weight="medium" color={palette.muted}>@</T>
        </Press>
        <Press onTap={() => insert('/')} radius={18} layout={{ width: 30, minHeight: 36, alignItems: 'center' }}>
          <T size={17} weight="medium" color={palette.muted}>/</T>
        </Press>
        <View layout={{ flexShrink: 1 }}>{chip('brain', model, onModel)}</View>
        {mode ? <View layout={{ flexShrink: 1 }}>{chip('shield', mode, onMode)}</View> : null}
        <View layout={{ flex: 1 }} />
        {working && !hasText
          ? <Press onTap={onStop} radius={18} background={palette.ink} layout={{ width: 36, minHeight: 36, height: 36, alignItems: 'center' }}>
            <View layout={{ width: 12, height: 12 }} style={{ background: palette.bg, cornerRadius: 3 }} />
          </Press>
          : <Press onTap={() => void submit()} radius={18} background={hasText && !sending ? palette.accent : palette.hover}
            layout={{ width: 36, minHeight: 36, height: 36, alignItems: 'center' }}>
            <Icon name="arrowUp" size={19} color={hasText && !sending ? 0xffffffff : palette.faint} />
          </Press>}
      </View>
    </View>
  </View>
}


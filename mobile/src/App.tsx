import { useEffect, useMemo, useRef, useState } from 'react'
import { Linking } from 'nitro-ui-core'
import {
  ScrollView, ScrollViewContent, TapGestureRecognizer, Text, TextInput, View,
  useKeyboardInset, useSafeAreaInsets,
} from 'nitro-ui-renderer'
import { Host } from './host'
import type { Agent, Chat, Job, Project } from './host'

const colors = { background: 0x101218ff, panel: 0x232733ff, text: 0xf5f6f9ff, muted: 0xa7afbeff, accent: 0xb5d2fcff }
const sections = ['Agents', 'Files', 'Terminal', 'Previews'] as const
type Section = typeof sections[number]
type Entry = { name: string; directory: boolean }
type Preview = { name: string; share_url: string }
type Link = { api: Host; projects: Project[]; terminal: boolean; agents: Agent[] }

function Label({ children, title = false, muted = false }: { children: (string | number | null | undefined) | (string | number | null | undefined)[]; title?: boolean; muted?: boolean }) {
  return <Text fontSize={title ? 26 : 15} fontWeight={title ? 'bold' : 'regular'} color={muted ? colors.muted : colors.text}>{Array.isArray(children) ? children.join('') : String(children ?? '')}</Text>
}

function Button({ title, onTap }: { title: string; onTap: () => void }) {
  const action = useRef(onTap)
  action.current = onTap
  const gestures = useMemo(() => {
    const gesture = new TapGestureRecognizer()
    gesture.onTap = () => { action.current() }
    return [gesture]
  }, [])
  return <View gestureRecognizers={gestures} layout={{ padding: 12 }} style={{ background: colors.panel, cornerRadius: 8 }}>
    <Text color={colors.accent} fontSize={15}>{title}</Text>
  </View>
}

function Field({ placeholder, onChange }: { placeholder: string; onChange: (text: string) => void }) {
  return <TextInput placeholder={placeholder} onTextChanged={event => onChange(event.text)}
    layout={{ padding: 12, minHeight: 46 }}
    style={{ background: 0x88888845, cornerRadius: 8 }} />
}

export function App() {
  const { top, bottom } = useSafeAreaInsets()
  const keyboard = useKeyboardInset()
  const [link, setLink] = useState<Link>()
  const [project, setProject] = useState<Project>()
  const [section, setSection] = useState<Section>('Agents')
  const [error, setError] = useState('')
  const [connectBusy, setConnectBusy] = useState(false)
  const address = useRef('')
  const credential = useRef('')

  async function connect() {
    setConnectBusy(true)
    setError('')
    try {
      const api = new Host(address.current, credential.current)
      const state = await api.call<{ projects: Project[]; terminal: boolean }>('projects.list')
      const agents = await api.call<Agent[]>('agents.list')
      credential.current = ''
      setLink({ api, ...state, agents })
      setProject(state.projects[0])
    } catch (error) {
      setError(String(error))
    } finally {
      setConnectBusy(false)
    }
  }

  return <View layout={{ flex: 1, paddingTop: top, paddingBottom: Math.max(bottom, keyboard), paddingHorizontal: 16 }}
    style={{ background: colors.background }}>
    <ScrollView layout={{ flex: 1 }}>
      <ScrollViewContent layout={{ gap: 12, paddingVertical: 14 }}>
        <Label title>{project?.name ?? 'Vibe Mobile'}</Label>
        {error && <Label>{error}</Label>}
        {!link ? <>
          <Field placeholder="https://vibe.your-tailnet.ts.net" onChange={value => { address.current = value }} />
          <Field placeholder="Pairing credential" onChange={value => { credential.current = value }} />
          <Button title={connectBusy ? 'Connecting…' : 'Connect to Mac'} onTap={() => { if (!connectBusy) void connect() }} />
        </> : <>
          <Button title={project ? 'Switch project' : 'Disconnect'} onTap={() => {
            setError('')
            if (project) setProject(undefined)
            else { setLink(undefined); credential.current = '' }
          }} />
          {!project ? link.projects.map(item =>
            <Button key={item.id} title={item.name} onTap={() => setProject(item)} />
          ) : <>
            <View layout={{ flexDirection: 'row', flexWrap: 'wrap', gap: 5 }}>
              {sections.filter(item => item !== 'Terminal' || link.terminal).map(item =>
                <Button key={item} title={item} onTap={() => { setError(''); setSection(item) }} />
              )}
            </View>
            <ProjectView key={project.id + section} link={link} project={project} section={section} onError={setError} />
          </>}
        </>}
      </ScrollViewContent>
    </ScrollView>
  </View>
}

function ProjectView({ link, project, section, onError }: {
  link: Link; project: Project; section: Section; onError: (error: string) => void
}) {
  const [chats, setChats] = useState<Chat[]>([])
  const [bridgeWarning, setBridgeWarning] = useState('')
  const [jobs, setJobs] = useState<Job[]>([])
  const [previews, setPreviews] = useState<Preview[]>([])
  const [files, setFiles] = useState<Entry[]>([])
  const [fileCount, setFileCount] = useState(0)
  const [path, setPath] = useState('')
  const [file, setFile] = useState<{ name: string; text: string }>()
  const [selection, setSelection] = useState('')
  const [chat, setChat] = useState<Chat>()
  const [job, setJob] = useState<Job>()
  const [offset, setOffset] = useState<number>()
  const [draftCount, setDraftCount] = useState(0)
  const [busy, setBusy] = useState(false)
  const draft = useRef('')
  const api = link.api

  useEffect(() => {
    let active = true
    let timer: ReturnType<typeof setTimeout>
    const params = { project: project.id, id: selection, path, offset }
    async function refresh() {
      try {
        if (section === 'Agents' && selection) {
          const result = await api.call<Chat>('chat.get', params)
          if (active) setChat(result)
        } else if (section === 'Agents') {
          const result = await api.call<Chat[]>('chats.list', params)
          if (active) setChats(result)
          const bridge = await api.call<{ enabled: boolean; connected: boolean; error?: string }>('desktop.status')
          if (active) setBridgeWarning(bridge.enabled
            ? (bridge.connected ? '' : (bridge.error ?? 'Desktop bridge is unavailable.'))
            : 'Desktop bridge is disabled. Showing sessions owned by Vibe Host.')
        } else if (section === 'Terminal' && selection) {
          const result = await api.call<Job>('job.get', params)
          if (active) setJob(result)
        } else if (section === 'Terminal') {
          const result = await api.call<Job[]>('jobs.list', params)
          if (active) setJobs(result)
        } else if (section === 'Previews') {
          const result = await api.call<Preview[]>('previews.list', params)
          if (active) setPreviews(result)
        } else {
          const result = await api.call<{ entries: Entry[]; total: number }>('files.list', params)
          if (active) { setFiles(result.entries); setFileCount(result.total) }
        }
      } catch (error) {
        if (active) onError(String(error))
      } finally {
        if (active && section !== 'Files') timer = setTimeout(refresh, 1_500)
      }
    }
    void refresh()
    return () => { active = false; clearTimeout(timer) }
  }, [api, project.id, section, onError, selection, path, offset])

  async function act(action: () => Promise<void>) {
    if (busy) return
    setBusy(true)
    onError('')
    try { await action() } catch (error) { onError(String(error)) } finally { setBusy(false) }
  }

  async function mutate(method: string, args: Record<string, unknown> = {}) {
    return api.mutate<{ id: string }>(method, { project: project.id, id: selection, ...args })
  }

  function clearDraft() { draft.current = ''; setDraftCount(value => value + 1) }
  const back = () => { setChat(undefined); setJob(undefined); setSelection(''); setOffset(undefined); clearDraft() }
  if (section === 'Agents') {
    if (!selection) return <>
      {bridgeWarning && <Label muted>{bridgeWarning}</Label>}
      {link.agents.map(agent => <Button key={agent.id} title={'New ' + agent.name} onTap={() => void act(async () => {
        setSelection((await mutate('chat.start', { agent: agent.id })).id)
      })} />)}
      {chats.map(item => <Button key={item.id} title={`${item.title ?? item.agent} · ${item.pending_approvals.length ? 'Needs approval' : item.status}`}
        onTap={() => setSelection(item.id)} />)}
    </>
    return <>
      <Button title="All conversations" onTap={back} />
      <Label muted>{chat?.status ?? 'Loading conversation…'}</Label>
      {chat?.error && <Label>{chat.error}</Label>}
      {chat?.session && chat.source !== 'desktop' && (chat.status === 'archived' || chat.status === 'failed') &&
        <Button title="Reopen agent session" onTap={() => void act(async () => { await mutate('chat.reopen') })} />}
      {chat?.pending_approvals.map(approval => <View key={approval.id} layout={{ gap: 6 }}>
        <Label>{approval.title}</Label>
        {approval.options.map(option => <Button key={option.id} title={option.label} onTap={() => void act(async () => {
          await mutate('chat.approve', { approval: approval.id, option: option.id, turn: approval.turn, item: approval.item })
        })} />)}
      </View>)}
      {(chat?.offset ?? 0) > 0 && <Button title="Earlier messages" onTap={() => setOffset(Math.max(0, (chat?.offset ?? 0) - 5))} />}
      {offset !== undefined && <Button title="Latest messages" onTap={() => setOffset(undefined)} />}
      {chat?.turns?.map((turn, index) => <View key={(chat.offset ?? 0) + index} layout={{ gap: 7 }}>
        <Label>{turn.prompt}</Label>
        {turn.thought && <Label muted>{turn.thought}</Label>}
        {turn.plan?.map((item, index) => <Label key={index} muted>{item.status} · {item.content}</Label>)}
        <Label muted>{turn.text ?? turn.items?.map(item => item.text ?? item.title).filter(Boolean).join('\n')}</Label>
        {turn.tools?.map((tool, index) => <Label key={index} muted>{tool.title} {tool.status}</Label>)}
      </View>)}
      {chat?.status === 'working' || chat?.busy ? <Button title="Stop agent" onTap={() => void act(async () => { await mutate('chat.stop') })} /> : null}
      {chat?.status === 'ready' && !chat.busy && <>
        <Field key={draftCount} placeholder="Message the agent" onChange={value => { draft.current = value }} />
        <Button title="Send" onTap={() => void act(async () => { await mutate('chat.send', { text: draft.current }); clearDraft() })} />
      </>}
    </>
  }

  if (section === 'Files') return file ? <>
    <Button title="Back to files" onTap={() => setFile(undefined)} />
    <Label>{file.name}</Label>
    <Label muted>{file.text}</Label>
  </> : <>
    {path && <Button title="Parent directory" onTap={() => { setPath(path.split('/').slice(0, -1).join('/')); setOffset(undefined) }} />}
    {path && <Label muted>{path}</Label>}
    {files.map(entry => <Button key={entry.name} title={entry.name + (entry.directory ? '/' : '')} onTap={() => {
      const next = path ? path + '/' + entry.name : entry.name
      if (entry.directory) { setPath(next); setOffset(undefined) }
      else void act(async () => setFile({ name: next, text: await api.text(project.id, next) }))
    }} />)}
    {!!offset && <Button title="Previous files" onTap={() => setOffset(Math.max(0, offset - 200))} />}
    {(offset ?? 0) + files.length < fileCount && <Button title="More files" onTap={() => setOffset((offset ?? 0) + 200)} />}
  </>

  if (section === 'Terminal') return selection ? <>
    <Button title="All commands" onTap={back} />
    <Label>{job?.command}</Label>
    {job?.running ? <Button title="Stop command" onTap={() => void act(async () => { await mutate('job.stop') })} /> :
      job && <Label muted>{job.exit_code === null ? 'Process ended' : 'Exit ' + job.exit_code}</Label>}
    <Label muted>{job?.output}</Label>
  </> : <>
    <Field key={draftCount} placeholder="Command in this project" onChange={value => { draft.current = value }} />
    <Button title="Run command" onTap={() => void act(async () => {
      setSelection((await mutate('job.start', { command: draft.current })).id)
      clearDraft()
    })} />
    {jobs.map(item => <Button key={item.id} title={item.command} onTap={() => setSelection(item.id)} />)}
  </>

  return previews.length ? previews.map(preview =>
    <Button key={preview.name} title={preview.name} onTap={() => void act(async () => {
      if (!preview.share_url.startsWith('https://')) throw new Error('Preview requires HTTPS.')
      await Linking.openURL(preview.share_url)
    })} />
  ) : <Label muted>Share a running preview from the Vibe desktop Run menu.</Label>
}

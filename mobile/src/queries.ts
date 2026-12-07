import { Host } from './host'
import type { Agent, Chat, ChatDetail, HistoryItem, Index, Project } from './host'
import { useQuery } from './store'
import type { Session } from './session'
// ---------- queries: one key and topic per thing, see docs/protocol.md ----------

export function useProjects({ api, store }: Session) {
  return useQuery(store, 'projects', ['projects'],
    () => api.call<{ projects: Project[]; terminal: boolean }>('projects.list'))
}

export function useAgents({ api, store }: Session) {
  return useQuery(store, 'agents', ['agents'], () => api.call<Agent[]>('agents.list'))
}

export function useLive({ api, store }: Session) {
  return useQuery(store, 'live', ['live'], () => api.call<Chat[]>('live.list'))
}

export function useHistory({ api, store }: Session, project?: string) {
  return useQuery(store, project && `history:${project}`, [`chats:${project}`],
    () => api.call<HistoryItem[]>('history.list', { project }))
}

export function useIndex({ api, store }: Session, project?: string) {
  return useQuery(store, project && `index:${project}`, [`index:${project}`],
    () => api.call<Index>('complete.index', { project }))
}

export const chatKey = (id: string) => `chat:${id}`

/** Fetches only the turns that can have changed: the last one we have, and newer. */
export async function loadChat(api: Host, project: string, id: string, previous?: ChatDetail): Promise<ChatDetail> {
  if (!previous || previous.id !== id) return api.call<ChatDetail>('chat.get', { project, id })
  const from = previous.offset + Math.max(0, previous.turns.length - 1)
  const next = await api.call<ChatDetail>('chat.get', { project, id, from })
  if (next.offset !== from) return api.call<ChatDetail>('chat.get', { project, id })
  return { ...next, offset: previous.offset, turns: [...previous.turns.slice(0, from - previous.offset), ...next.turns] }
}

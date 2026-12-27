import type { AgentSession, ProviderResumeCursor, ProviderSessionSummary, WakuClient } from '@waku/client'
import { newTask } from './new-task'
import { newProject } from './projects'

export function providerNativeId(cursor: ProviderResumeCursor) {
  return 'threadId' in cursor ? cursor.threadId
    : 'conversationId' in cursor ? cursor.conversationId : cursor.sessionId
}

export function providerSessionKey(cursor: ProviderResumeCursor) {
  return JSON.stringify([cursor.provider, providerNativeId(cursor)])
}

export async function importProviderSession(
  client: WakuClient, summary: ProviderSessionSummary, current: () => boolean,
  selectedTask?: AgentSession,
) {
  function check() {
    if (!client.connected || !current()) throw new Error('The provider session picker is no longer active.')
  }
  async function loadCatalog() {
    check()
    const catalog = await client.request({ type: 'loadTaskState' })
    check()
    if (catalog.type !== 'taskState') throw new Error('Could not load the task catalog.')
    return catalog
  }
  const key = providerSessionKey(summary.cursor)
  const findExisting = (tasks: readonly AgentSession[]) => tasks.find((task) =>
    task.provider_cursor && providerSessionKey(task.provider_cursor) === key)
  const existing = findExisting((await loadCatalog()).sessions)
  if (existing) return { task: existing, project: undefined }
  const loaded = await client.request({
    type: 'loadProviderSession', cursor: summary.cursor, cwd: summary.cwd, updatedAt: summary.updated_at,
  })
  check()
  if (loaded.type !== 'providerSessionHistory') throw new Error('The provider session history could not be loaded.')
  const catalog = await loadCatalog()
  const concurrent = findExisting(catalog.sessions)
  if (concurrent) return { task: concurrent, project: undefined }
  const cwd = loaded.resolvedCwd || summary.cwd
  if (!cwd) throw new Error('The provider session does not have an available checkout.')
  const existingProject = catalog.projects.find((project) => project.path === cwd && project.kind !== 'friends')
  const project = existingProject ?? newProject(cwd)
  const created = summary.created_at || Math.floor(Date.now() / 1000)
  const updated = Math.max(created, summary.updated_at)
  const task: AgentSession = {
    ...newTask(project.id, summary.cursor.provider),
    ...(selectedTask?.project_id === project.id ? { runtime_mode: selectedTask.runtime_mode } : {}),
    auto_title: summary.title,
    provider_cursor: summary.cursor,
    created_at: created,
    updated_at: updated,
    last_reply_at: loaded.history.messages.length || loaded.history.turns.length ? updated : null,
    messages: loaded.history.messages,
    turns: loaded.history.turns,
  }
  const response = await client.request({
    type: 'saveTaskState', projects: existingProject ? [] : [project], sessions: [task],
    liveSessionIds: [task.id], sessionTails: [],
  })
  const saved = response.type === 'taskStateSaved' && response.sessions.find((row) => row.id === task.id)
  if (!saved || saved.project_id !== project.id)
    throw new Error('The daemon did not acknowledge the imported task.')
  return { task: saved, project: existingProject ? undefined : project }
}

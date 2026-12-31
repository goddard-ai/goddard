import type { AgentSession, MessageAttachment, WakuClient } from '@waku/client'
import { newTask } from './new-task'
import type { AnnotationSubmission } from './annotation-submission'
import type { RemoteQueue } from './remote-follow-ups'
import { retireWorkspace } from './workspace-use'
import { loadComposerTarget, needsFollowUpQueue, sendLocalComposerPrompt } from './send-prompt'
import { closePanelTab, type PanelTabs, type PanelTab } from './panel-tabs'

export type SideChatTab = Extract<PanelTab, { kind: 'sideChat' }>

export function parseSideCommand(text: string) {
  const match = /^\/side(?:\s+([\s\S]*))?$/u.exec(text.trim())
  return match ? { prompt: match[1]?.trim() || null } : null
}

export function newSideChat(parent: AgentSession): AgentSession {
  if (
    parent.side_chat_of ||
    parent.archived_at != null ||
    parent.friend_peer_id ||
    (parent.workspace?.kind === 'worktree' && parent.workspace.adoptedBy)
  )
    throw new Error('This task cannot open a side chat.')
  return {
    ...newTask(parent.project_id, parent.provider),
    side_chat_of: parent.id,
    workspace: parent.workspace?.kind === 'worktree' ? { ...parent.workspace } : { kind: 'local' },
    model: parent.model,
    runtime_mode: parent.runtime_mode,
    environment: parent.environment,
    reasoning_effort: parent.reasoning_effort,
    service_tier: parent.service_tier,
    context_window: parent.context_window,
    agent_preset: parent.agent_preset,
    auto_route:
      !!parent.auto_route &&
      !parent.provider_cursor &&
      !parent.turns.some((turn) => turn.provider_turn_started),
    incognito: !!parent.incognito,
  }
}

type Child = Pick<
  AgentSession,
  | 'id'
  | 'side_chat_of'
  | 'project_id'
  | 'incognito'
  | 'boss_managed'
  | 'friend_peer_id'
  | 'archived_at'
>

export function ownsSideChat(
  parent: Pick<AgentSession, 'id' | 'project_id' | 'incognito'>,
  child: Child,
) {
  return (
    child.side_chat_of === parent.id &&
    child.id !== parent.id &&
    child.project_id === parent.project_id &&
    !!child.incognito === !!parent.incognito &&
    !child.boss_managed &&
    !child.friend_peer_id &&
    child.archived_at == null
  )
}

export async function createSideChat(
  client: WakuClient,
  selected: AgentSession,
  current: () => boolean,
) {
  const parent = await loadComposerTarget(client, selected)
  if (!current()) throw new Error('The parent task changed.')
  const child = newSideChat(parent)
  const reply = await client.request({
    type: 'saveTaskState',
    projects: [],
    sessions: [child],
    liveSessionIds: [child.id],
    sessionTails: [],
  })
  const saved = reply.type === 'taskStateSaved' && reply.sessions.find((row) => row.id === child.id)
  if (!saved || !ownsSideChat(parent, saved))
    throw new Error('The daemon did not save the side chat.')
  return saved
}

export async function closeSideChat(client: WakuClient, tab: SideChatTab, current: () => boolean) {
  const removed = await retireWorkspace([tab.taskId], async () => {
    const result = await client.request({ type: 'hydrateSession', sessionId: tab.taskId })
    if (result.type !== 'session' || !current()) throw new Error('The side chat changed.')
    const child = result.session
    if (!child) return
    if (child.id !== tab.taskId || !ownsSideChat(tab.parent, child))
      throw new Error('The side chat no longer belongs to this task.')
    const reply = await client.request({ type: 'removeSession' }, child.id)
    if (reply.type !== 'ack') throw new Error('Could not close the side chat.')
  })
  if (!removed) throw new Error('Wait for the side chat to finish sending.')
}

export function sideChatTab(
  scope: string,
  daemon: string,
  parent: Pick<AgentSession, 'id' | 'project_id' | 'incognito'>,
  child: Child,
  label: string,
  focus = true,
  messageId?: string,
): SideChatTab {
  if (!ownsSideChat(parent, child)) throw new Error('The side chat no longer belongs to this task.')
  return {
    kind: 'sideChat',
    scope,
    daemon,
    id: 'side:' + JSON.stringify([scope, daemon, child.id]),
    taskId: child.id,
    visit: crypto.randomUUID(),
    label,
    focus,
    messageId,
    parent: { id: parent.id, project_id: parent.project_id, incognito: parent.incognito },
  }
}

const consumed = new WeakSet<{ version: number }>()
export function claimSidePrompt(opening: { version: number }, version: number | undefined) {
  if (consumed.has(opening)) return false
  consumed.add(opening)
  return version === opening.version
}

export function syncSideChats(
  state: PanelTabs,
  scope: string,
  daemon: string,
  sessions: readonly AgentSession[],
  fallback: string,
) {
  let next = state
  for (const tab of state.tabs) {
    if (tab.kind !== 'sideChat' || tab.scope !== scope) continue
    const task = sessions.find((item) => item.id === tab.taskId)
    if (tab.daemon !== daemon || (task ? !ownsSideChat(tab.parent, task) : !tab.initial)) {
      next = closePanelTab(next, tab)
      continue
    }
    if (!task) continue
    const label =
      task.title.trim() && task.title.trim() !== 'New task'
        ? task.title.trim()
        : task.auto_title?.trim() || fallback
    if (tab.initial || label !== tab.label)
      next = {
        ...next,
        tabs: next.tabs.map((item) =>
          item === tab ? { ...tab, label, initial: undefined } : item,
        ),
      }
  }
  return next
}

type SideQueue = Pick<RemoteQueue, 'allowsComposerSend' | 'enqueue' | 'enqueueSteer'>
export async function sendSidePrompt(
  client: WakuClient,
  tab: SideChatTab,
  task: AgentSession,
  text: string,
  attachments: MessageAttachment[],
  steer: boolean,
  annotations: AnnotationSubmission | undefined,
  continuing: boolean,
  owner: {
    current(): boolean
    observe(): Promise<void>
    queue(id: string): Promise<SideQueue | null>
    record(taskId: string, messageId: string): void
  },
) {
  const check = () => {
    if (!owner.current() || task.id !== tab.taskId || !ownsSideChat(tab.parent, task))
      throw new Error('The side chat changed.')
  }
  check()
  const queue = await owner.queue(task.id)
  check()
  if (!queue?.allowsComposerSend(task.id, client))
    throw new Error('Wait for side chat recovery before sending.')
  const latest = await loadComposerTarget(client, task, steer)
  check()
  if (!ownsSideChat(tab.parent, latest)) throw new Error('The side chat changed.')
  if (needsFollowUpQueue(latest)) {
    if (continuing) throw new Error('The task already resumed.')
    const receipt = steer
      ? await queue.enqueueSteer(latest, text, attachments, annotations)
      : await queue.enqueue(latest, text, attachments, annotations)
    return latest.incognito ? undefined : receipt
  }
  return sendLocalComposerPrompt(
    client,
    task,
    text,
    owner.observe,
    attachments,
    annotations,
    check,
    owner.record,
    continuing,
  )
}

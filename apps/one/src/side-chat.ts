import type { AgentSession, MessageAttachment, WakuClient } from '@waku/client'
import { activateLocalDraft, newTask, prepareNewTask } from './new-task'
import { commandPresentation, resolveAnnotatedCommand } from './command-submission'
import type { AnnotationSubmission } from './annotation-submission'
import type { RemoteQueue } from './remote-follow-ups'
import { retireWorkspace } from './workspace-use'
import {
  sendPrompt,
  loadComposerTarget,
  needsFollowUpQueue,
  sendLocalComposerPrompt,
} from './send-prompt'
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
  // The daemon rejects empty rows. A bare /side is a local draft until
  // its first turn has real message and turn IDs.
  return newSideChat(parent)
}

export async function closeSideChat(client: WakuClient, tab: SideChatTab, current: () => boolean) {
  if (tab.initial && !registered.has(tab.initial)) return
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

// Rust submits the argument to /side as a plain provider message. Only
// subsequent user edits can invoke local commands inside the child.
export function isSideOpening(opening: SideChatTab['opening'], version: number | undefined) {
  return !!opening && opening.version === version
}

const consumed = new WeakSet<{ version: number }>()
export function claimSidePrompt(opening: { version: number }, version: number | undefined) {
  if (consumed.has(opening)) return false
  consumed.add(opening)
  return isSideOpening(opening, version)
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

type PreparedSideChat = ReturnType<typeof prepareNewTask> & {
  expectedProjectPath: string
  originalAnnotations?: AnnotationSubmission
}
// Each tab owns a fresh parent binding which survives catalog and title updates.
// A save acknowledgement can be lost even after the child appears in the catalog.
const attempts = new WeakMap<SideChatTab['parent'], PreparedSideChat>()
const registered = new WeakSet<AgentSession>()

export function sideDraftGoal(
  tab: SideChatTab,
  current: () => boolean,
  refresh: () => void,
): import('./goal-draft').GoalDraftOwner | undefined {
  const draft = tab.initial
  if (!draft) return
  return {
    current: () => current() && !registered.has(draft) && !attempts.has(tab.parent),
    created(saved) {
      if (saved.id !== draft.id || !ownsSideChat(tab.parent, saved))
        throw new Error('The side chat changed.')
      registered.add(draft)
      refresh()
    },
    // Side chats inherit a checkout and never provision their own.
    retainWorkspace() {},
  }
}

// A model choice carries a full session. Keep the draft's ownership,
// checkout, permissions and title independent of that snapshot.
export function sideModelOptions(task: AgentSession) {
  const {
    provider,
    model,
    reasoning_effort,
    service_tier,
    context_window,
    agent_preset,
    auto_route,
    route_decision,
  } = task
  return {
    provider,
    model,
    reasoning_effort,
    service_tier,
    context_window,
    agent_preset,
    auto_route,
    route_decision,
  }
}

export type SideDraftChange =
  Pick<AgentSession, 'title'> | Partial<ReturnType<typeof sideModelOptions>>

export function editSideDraft(tab: SideChatTab, change: SideDraftChange) {
  const draft = tab.initial
  if (!draft || registered.has(draft) || attempts.has(tab.parent))
    throw new Error('Wait for the first side chat turn to appear.')
  return (state: PanelTabs): PanelTabs => ({
    ...state,
    tabs: state.tabs.map((item) =>
      item.kind === 'sideChat' && item.parent === tab.parent && item.initial === draft
        ? {
            ...item,
            initial: { ...draft, ...change },
            label: 'title' in change ? change.title : item.label,
          }
        : item,
    ),
  })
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
    cwd?: string
    suggestion?: boolean
    prepare?: (
      draft: AgentSession,
      text: string,
      check: () => void,
    ) => Promise<{ task: AgentSession; projectPath: string }>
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
  async function resolve(session: AgentSession, cwd?: string, liveSteer = false) {
    if (continuing || owner.suggestion) return annotations
    const presentation = commandPresentation(text, annotations)
    if (!presentation || (!text.trimStart().startsWith('/') && !text.includes('[skill ')))
      return presentation
    const root = session.workspace?.kind === 'worktree' ? session.workspace.path : cwd
    if (!root) throw new Error('The side chat checkout is unavailable.')
    const result = await resolveAnnotatedCommand(
      client,
      session,
      root,
      text,
      attachments,
      presentation,
      liveSteer && !annotations?.draft.annotations.length ? 'skills' : 'all',
    )
    check()
    return result
  }
  let attempt = attempts.get(tab.parent)
  if (!attempt && tab.initial && registered.has(tab.initial))
    throw new Error('Wait for the first side chat turn to appear.')
  if (attempt || tab.initial) {
    const parent = await client.request({ type: 'hydrateSession', sessionId: tab.parent.id })
    check()
    if (
      parent.type !== 'session' ||
      !parent.session ||
      parent.session.archived_at != null ||
      parent.session.side_chat_of ||
      !ownsSideChat(parent.session, task)
    )
      throw new Error('The parent task changed.')
    const retry = !!attempt
    if (!attempt) {
      if (!owner.prepare) throw new Error('The side chat project is unavailable.')
      const prepared = await owner.prepare(task, text, check)
      check()
      const presentation = await resolve(prepared.task, prepared.projectPath)
      check()
      attempt = {
        ...prepareNewTask(prepared.task, text, attachments, presentation),
        originalAnnotations: annotations,
        expectedProjectPath: prepared.projectPath,
      }
    } else if (
      attempt.text !== text.trim() ||
      JSON.stringify(attempt.attachments) !== JSON.stringify(attachments) ||
      JSON.stringify(attempt.originalAnnotations) !== JSON.stringify(annotations)
    ) {
      throw new Error('Review the first side chat prompt before retrying.')
    }
    const first = attempt
    await activateLocalDraft(client, first, retry, check, () => {
      attempts.set(tab.parent, first)
      if (tab.initial) registered.add(tab.initial)
    })
    check()
    await sendPrompt(
      client,
      first.task,
      text,
      owner.observe,
      undefined,
      first,
      attachments,
      false,
      undefined,
      first.annotations,
      check,
      task.incognito ? undefined : ({ taskId, messageId }) => owner.record(taskId, messageId),
    )
    attempts.delete(tab.parent)
    return task.incognito ? undefined : first.messageId
  }
  const queue = await owner.queue(task.id)
  check()
  if (!queue?.allowsComposerSend(task.id, client))
    throw new Error('Wait for side chat recovery before sending.')
  let latest = await loadComposerTarget(client, task, steer)
  check()
  if (!ownsSideChat(tab.parent, latest)) throw new Error('The side chat changed.')
  const liveSteer = steer && needsFollowUpQueue(latest)
  const presentation = await resolve(latest, owner.cwd, liveSteer)
  check()
  if (presentation !== annotations) {
    latest = await loadComposerTarget(client, latest, steer)
    check()
    if (
      !queue.allowsComposerSend(task.id, client) ||
      liveSteer !== (steer && needsFollowUpQueue(latest))
    )
      throw new Error('The side chat changed. Review the draft before sending.')
  }
  if (needsFollowUpQueue(latest)) {
    if (continuing) throw new Error('The task already resumed.')
    const receipt = steer
      ? await queue.enqueueSteer(latest, text, attachments, presentation)
      : await queue.enqueue(latest, text, attachments, presentation)
    return latest.incognito ? undefined : receipt
  }
  return sendLocalComposerPrompt(
    client,
    task,
    text,
    owner.observe,
    attachments,
    presentation,
    check,
    owner.record,
    continuing,
  )
}

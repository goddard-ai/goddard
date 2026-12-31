import { recordOperation } from './action-journal'
import {
  attachmentPromptToken,
  type AgentSession,
  type MessageAttachment,
  type ProviderKind,
  type WakuClient,
} from '@waku/client'
import type { AnnotationSubmission } from './annotation-submission'
import type { MaterializedDraftWorktree } from './draft-workspace'

export function newTask(projectId: string, provider: ProviderKind = 'codex'): AgentSession {
  const now = Math.floor(Date.now() / 1000)
  return {
    id: crypto.randomUUID(),
    title: 'New task',
    auto_title: null,
    project_id: projectId,
    workspace: { kind: 'local' },
    provider,
    model: null,
    runtime_mode: 'autoAcceptEdits',
    reasoning_effort: null,
    service_tier: null,
    context_window: null,
    agent_preset: null,
    status: 'idle',
    created_at: now,
    updated_at: now,
    last_reply_at: null,
    provider_cursor: null,
    available_commands: [],
    context_usage: null,
    provider_session_id: null,
    messages: [],
    transcript_blocks: [],
    turns: [],
    queued_messages: [],
  }
}

/** Persist the first turn so the daemon owns the task before provider startup. */
export function prepareNewTask(
  draft: AgentSession,
  text: string,
  attachments: MessageAttachment[] = [],
  annotations?: AnnotationSubmission,
) {
  const now = Math.floor(Date.now() / 1000)
  const turnId = crypto.randomUUID()
  const messageId = crypto.randomUUID()
  const prepared: AgentSession = {
    ...draft,
    ...(annotations?.requestAgentRename ? { agent_rename_allowed: true } : {}),
    status: 'connecting',
    updated_at: now,
    last_reply_at: now,
    messages: [
      {
        id: messageId,
        turn_id: turnId,
        role: 'user',
        content:
          `${annotations?.providerPrefix ?? ''}${annotations?.providerBody ?? [text.trim(), attachments.map(attachmentPromptToken).join(' ')].filter(Boolean).join(' ')}`.trimEnd(),
        ...(annotations?.atoms && { atoms: annotations.atoms }),
        display_content: annotations?.bubble ?? (attachments.length ? text.trim() : null),
        attachments,
        created_at: now,
        streaming: false,
      },
    ],
    turns: [
      {
        id: turnId,
        turn_count: 1,
        status: 'running',
        provider_turn_started: false,
        provider_resume_at: null,
        started_at: now,
        completed_at: null,
        checkpoint: null,
      },
    ],
  }
  return {
    task: prepared, turnId, messageId, text: text.trim(), attachments, annotations,
    materializedWorktree: undefined as MaterializedDraftWorktree | undefined,
  }
}

// A dropped save reply leaves the first turn in the catalog. Never resubmit the
// original session snapshot over it. sendPrompt hydrates it and validates the
// prepared turn and message before creating a workspace or contacting a provider.
export async function activateLocalDraft(
  client: WakuClient,
  prepared: ReturnType<typeof prepareNewTask> & { expectedProjectPath: string },
  retry: boolean,
  checkCurrent: () => void,
  claim: () => void,
) {
  checkCurrent()
  const catalog = await client.request({ type: 'loadTaskState' })
  checkCurrent()
  if (catalog.type !== 'taskState') throw new Error('Could not check the draft project.')
  const project = catalog.projects.find((row) => row.id === prepared.task.project_id)
  if (!project || project.kind === 'friends' || project.path !== prepared.expectedProjectPath)
    throw new Error('The project checkout changed. Check the draft before sending.')
  const existing = catalog.sessions.find((row) => row.id === prepared.task.id)
  if (existing) {
    if (!retry || existing.project_id !== project.id || !!existing.incognito !== !!prepared.task.incognito)
      throw new Error('The task already exists. Open it before sending.')
    return
  }
  claim()
  await activateNewTask(client, prepared)
  recordOperation(client, prepared.task, 'new-task')
}

export async function activateNewTask(
  client: WakuClient,
  prepared: ReturnType<typeof prepareNewTask>,
) {
  const result = await client.request({
    type: 'saveTaskState',
    projects: [],
    liveSessionIds: [prepared.task.id],
    sessions: [prepared.task],
    sessionTails: [],
  })
  if (
    result.type !== 'taskStateSaved' ||
    !result.sessions.some((session) =>
      session.id === prepared.task.id &&
      (!prepared.annotations?.requestAgentRename || session.agent_rename_allowed),
    )
  )
    throw new Error('The daemon did not save the new task.')
}

/** Task creation persists the user message before the provider sees it. */
export function firstPromptStarted(
  task: AgentSession,
  projectId: string,
  first: { taskId: string; turnId: string },
  messageId: string,
) {
  return task.id === first.taskId && task.project_id === projectId && !task.incognito &&
    task.messages.some((message) =>
      message.role === 'user' && message.id === messageId && message.turn_id === first.turnId,
    ) &&
    task.turns.some((turn) => turn.id === first.turnId && turn.provider_turn_started === true)
}

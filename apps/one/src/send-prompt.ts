import { createDraftWorktree } from './draft-workspace'
import { startTaskRuntime } from './start-task-runtime'
import { withWorkspaceUse } from './workspace-use'
import {
  promptConfigurationForSession,
  reconcileSavedSession,
  sameSessionRuntimeOptions,
  attachmentPromptToken,
  type AgentSession,
  type MessageAttachment,
  type QueuedMessage,
  type WakuClient,
} from '@waku/client'

import type { AnnotationSubmission } from './annotation-submission'

export class PromptDeliveryUncertainError extends Error {
  constructor(
    message: string,
    readonly messageId: string,
  ) {
    super(message)
  }
}

/** Start or attach the selected task's runtime and submit an ordinary text turn. */
export function sendPrompt(...args: Parameters<typeof submitPrompt>) {
  return withWorkspaceUse(args[1].id, () => submitPrompt(...args))
}

export type BeforeRemotePrompt = (ids: {
  taskId: string
  turnId: string
  messageId: string
}) => void

export function sendRemotePrompt(
  client: WakuClient,
  task: AgentSession,
  text: string,
  observe: () => Promise<void>,
  attachments: MessageAttachment[],
  annotations: AnnotationSubmission | undefined,
  assertConnection: () => void,
  prepared?: { turnId: string; messageId: string; worktreeCreated?: (path: string) => void },
  beforePrompt?: BeforeRemotePrompt,
) {
  return sendPrompt(
    client,
    task,
    text,
    observe,
    undefined,
    prepared,
    attachments,
    annotations,
    assertConnection,
    beforePrompt,
  )
}

async function submitPrompt(
  client: WakuClient,
  selected: AgentSession,
  text: string,
  observe: () => Promise<void>,
  queued?: QueuedMessage,
  prepared?: { turnId: string; messageId: string; worktreeCreated?: (path: string) => void },
  attachments: MessageAttachment[] = [],
  annotations?: AnnotationSubmission,
  assertConnection?: () => void,
  beforePrompt?: BeforeRemotePrompt,
) {
  const body = queued
    ? text.trim()
    : [text.trim(), attachments.map(attachmentPromptToken).join(' ')].filter(Boolean).join(' ')
  const prompt = annotations
    ? `${annotations.providerPrefix}${annotations.providerBody ?? body}`.trimEnd()
    : body
  if (!prompt) throw new Error('Enter a message first.')
  const hydrated = await client.request({ type: 'hydrateSession', sessionId: selected.id })
  if (hydrated.type !== 'session' || !hydrated.session) throw new Error('Could not load the task.')
  let task = hydrated.session
  if (!sameSessionRuntimeOptions(selected, task))
    throw new Error('Task settings changed. Reload the task before sending.')
  if (task.archived_at || (task.workspace?.kind === 'worktree' && task.workspace.adoptedBy))
    throw new Error('This task cannot be resumed in its current workspace.')
  if (
    !prepared &&
    (task.status === 'connecting' ||
      task.status === 'working' ||
      task.status === 'waiting' ||
      task.status === 'background')
  )
    throw new Error('Queueing messages while a task is running is not available yet.')
  if (
    prepared &&
    (task.turns.at(-1)?.id !== prepared.turnId ||
      task.turns.at(-1)?.status !== 'running' ||
      !task.messages.some((message) => message.id === prepared.messageId))
  )
    throw new Error('The new task changed before its prompt was sent.')
  if (
    queued &&
    (!task.queued_messages?.some((item) => item.id === queued.id && item.durable) ||
      task.turns.at(-1)?.status !== 'completed')
  )
    throw new Error('This follow-up is no longer ready to send.')
  const catalog = await client.request({ type: 'loadTaskState' })
  if (catalog.type !== 'taskState') throw new Error('Could not load the task project.')
  const project = catalog.projects.find((item) => item.id === task.project_id)
  if (!project) throw new Error('The task project is unavailable.')
  if (task.workspace?.kind === 'newWorktree') {
    task = await createDraftWorktree(client, task, project.path, assertConnection)
    if (task.workspace?.kind !== 'worktree') throw new Error('The worktree is unavailable.')
    const worktree = task.workspace
    let saved
    try {
      prepared?.worktreeCreated?.(worktree.path)
      assertConnection?.()
      saved = await client.request({
        type: 'saveTaskState',
        projects: [],
        liveSessionIds: [task.id],
        sessions: [task],
        sessionTails: [],
      })
    } catch (cause) {
      throw new Error(
        `The worktree was created at ${worktree.path}, but the task could not be saved: ${cause instanceof Error ? cause.message : 'connection failed'}`,
      )
    }
    if (saved.type !== 'taskStateSaved')
      throw new Error(
        `The worktree was created at ${worktree.path}, but the daemon did not acknowledge the task.`,
      )
    const canonical = saved.sessions.find((entry) => entry.id === task.id)
    if (
      !canonical ||
      canonical.workspace?.kind !== 'worktree' ||
      canonical.workspace.path !== worktree.path
    )
      throw new Error(`The task changed while its worktree was created at ${worktree.path}.`)
    task = reconcileSavedSession(task, canonical)
  }
  const cwd = task.workspace?.kind === 'worktree' ? task.workspace.path : project.path
  const attached = await client.request({ type: 'attachSession' }, task.id)
  if (attached.type !== 'sessionRuntime') throw new Error('Could not attach to the task.')
  let runtimeId = attached.runtimeId
  // Like the existing clients, checkpoint failure does not prevent a prompt.
  assertConnection?.()
  try {
    await client.request({
      type: 'workspace',
      operation: {
        type: 'captureTurnStart',
        cwd,
        session_id: task.id,
        turn_count: prepared ? task.turns.length : task.turns.length + 1,
        history_generation: task.history_generation ?? 0,
      },
    })
  } catch {
    /* The provider can still continue without a checkpoint. */
  }
  if (!runtimeId) runtimeId = await startTaskRuntime(client, task, cwd, assertConnection)
  // The daemon owns the durable prompt projection; the matching IDs let all
  // clients recognize the same message and turn when its event is delivered.
  await observe()
  assertConnection?.()
  let response
  const messageId = prepared?.messageId ?? queued?.id ?? crypto.randomUUID()
  const turnId = prepared?.turnId ?? crypto.randomUUID()
  if (beforePrompt && (task.incognito || task.project_id !== selected.project_id))
    throw new Error('The remote task changed before submission.')
  beforePrompt?.({ taskId: task.id, turnId, messageId })
  try {
    response = await client.request(
      {
        type: 'promptWithConfiguration',
        configuration: queued?.configuration ?? promptConfigurationForSession(task),
        prompt,
        turnId,
        messageId,
        hidden: false,
        attachments: queued?.attachments ?? attachments,
        presentation: queued
          ? {
              content: queued.content,
              displayContent: queued.display_content ?? null,
              atoms: queued.atoms ?? [],
              fromDurableQueue: true,
            }
          : attachments.length || annotations
            ? {
                content: prompt,
                displayContent: annotations?.bubble ?? text.trim(),
                atoms: [],
                fromDurableQueue: false,
              }
            : null,
      },
      task.id,
      runtimeId,
    )
  } catch (cause) {
    const reason = cause instanceof Error ? cause.message : 'Connection failed.'
    throw new PromptDeliveryUncertainError(
      `${reason} The message may have been accepted; check the task before sending again.`,
      messageId,
    )
  }
  if (response.type !== 'ack') throw new Error('The daemon did not acknowledge the message.')
}

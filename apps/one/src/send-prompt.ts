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

export function sendRemotePrompt(
  client: WakuClient,
  task: AgentSession,
  text: string,
  observe: () => Promise<void>,
  attachments: MessageAttachment[],
  annotations: AnnotationSubmission | undefined,
  assertConnection: () => void,
) {
  return sendPrompt(
    client,
    task,
    text,
    observe,
    undefined,
    undefined,
    attachments,
    annotations,
    assertConnection,
  )
}

async function submitPrompt(
  client: WakuClient,
  selected: AgentSession,
  text: string,
  observe: () => Promise<void>,
  queued?: QueuedMessage,
  prepared?: { turnId: string; messageId: string },
  attachments: MessageAttachment[] = [],
  annotations?: AnnotationSubmission,
  assertConnection?: () => void,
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
    const baseBranch = task.workspace.baseBranch ?? null
    const created = await client.request({
      type: 'workspace',
      operation: {
        type: 'createWorktree',
        project_path: project.path,
        name: null,
        base_ref: baseBranch,
        sync_default_branch: false,
        sync_branches: [],
      },
    })
    if (created.type !== 'workspace' || created.result.type !== 'worktreeCreated')
      throw new Error('The daemon could not create the worktree.')
    const worktree = created.result.worktree
    task = {
      ...task,
      workspace: {
        kind: 'worktree',
        path: worktree.path,
        name: worktree.name,
        branch: null,
        baseBranch,
      },
    }
    let saved
    try {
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
  if (!runtimeId) {
    const settings = await client.request({ type: 'getSettings' })
    if (settings.type !== 'settings') throw new Error('Could not load provider settings.')
    const probe = await client.request({
      type: 'probeProvider',
      provider: task.provider,
      binaryOverride: settings.settings.provider_binary_overrides?.[task.provider] ?? null,
      discoverModels: false,
      probeVersion: false,
    })
    if (probe.type !== 'providerProbe' || !probe.probe.installed || !probe.probe.path)
      throw new Error('The selected provider is not installed or could not be found.')
    runtimeId = crypto.randomUUID()
    const started = await client.request(
      {
        type: 'start',
        options: {
          provider: task.provider,
          binary: probe.probe.path,
          cwd,
          mode: task.runtime_mode,
          model: task.model ?? null,
          reasoningEffort: task.reasoning_effort ?? null,
          serviceTier: task.service_tier ?? null,
          contextWindow: task.context_window ?? null,
          agentPreset: task.agent_preset ?? null,
          computerUseEnabled: false,
          readOwnTranscript:
            task.side_chat_of != null ||
            Boolean(task.suspended_provider_sessions?.length) ||
            task.pending_provider_context != null,
          providerCursor: task.provider_cursor as never,
        },
      },
      task.id,
      runtimeId,
    )
    if (started.type !== 'started') throw new Error('The daemon could not start the provider.')
  }
  // The daemon owns the durable prompt projection; the matching IDs let all
  // clients recognize the same message and turn when its event is delivered.
  await observe()
  assertConnection?.()
  let response
  const messageId = prepared?.messageId ?? queued?.id ?? crypto.randomUUID()
  try {
    response = await client.request(
      {
        type: 'promptWithConfiguration',
        configuration: queued?.configuration ?? promptConfigurationForSession(task),
        prompt,
        turnId: prepared?.turnId ?? crypto.randomUUID(),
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

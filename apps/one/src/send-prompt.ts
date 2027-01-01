import { reportPromptWarning } from './prompt-warning'
import { isProjectlessPath } from './projectless'
import { ensurePromptWorkspace } from './workspace-restoration'
import { recoverAssignedWorkspace, reportRecreatedWorktree, type RepairReceipt } from './task-workspace-recovery'
import { promptSubmitted } from './prompt-landing'
import { capturesGitCheckpoints, checkManagedQueue, checkReview, counselReviewPrompt, managedProject } from './managed-chats'
import { recordRetry } from './prompt-retries'
import { checkContinuation, continuePrompt, userStopped } from './continue-turn'
import { moveNotice } from './project-switch'
import { createDraftWorktree, type MaterializedWorktree, type MaterializedDraftWorktree } from './draft-workspace'
import { startTaskRuntime } from './start-task-runtime'
import { withWorkspaceUse } from './workspace-use'
import {
  promptConfigurationForSession,
  queuedMessageIsManagedGoal,
  reconcileSavedSession,
  sameSessionRuntimeOptions,
  taskEnvironment,
  attachmentPromptToken,
  type AgentSession,
  type MessageAttachment,
  type QueuedMessage,
  type WakuClient,
} from '@waku/client'
import type { AnnotationSubmission } from './annotation-submission'
import { copyComposerWorkItems, expandKnownComposerWorkItems } from './composer-work-items'

export class PreparedTaskChangedError extends Error {}

export class PromptDeliveryUncertainError extends Error {
  constructor(
    message: string,
    readonly messageId: string,
  ) {
    super(message)
  }
}

function assertRewindSendMatches(
  expected: AgentSession,
  current: AgentSession,
  checkCursor: boolean,
) {
  const turnsMatch =
    expected.turns.length === current.turns.length &&
    expected.turns.every(
      (turn, index) =>
        current.turns[index]?.id === turn.id &&
        current.turns[index]?.turn_count === turn.turn_count,
    )
  if (
    current.id !== expected.id ||
    (current.history_generation ?? 0) !== (expected.history_generation ?? 0) ||
    (current.metadata_revision ?? 0) !== (expected.metadata_revision ?? 0) ||
    current.project_id !== expected.project_id ||
    JSON.stringify(current.workspace ?? null) !== JSON.stringify(expected.workspace ?? null) ||
    (checkCursor &&
      JSON.stringify(current.provider_cursor ?? null) !==
        JSON.stringify(expected.provider_cursor ?? null)) ||
    !sameSessionRuntimeOptions(expected, current) ||
    current.archived_at != null ||
    !turnsMatch
  )
    throw new Error('The task changed after the rewind. Check its history before sending the edit.')
}

/** Start or attach the selected task's runtime and submit an ordinary text turn. */
export function sendPrompt(...args: Parameters<typeof submitPrompt>) {
  return withWorkspaceUse(args[1].id, () => submitPrompt(...args))
}

export type BeforePrompt = (ids: {
  taskId: string
  turnId: string
  messageId: string
}) => void

type PreparedPrompt = {
  worktreeOptions?: import('./draft-workspace').WorktreeOptions
  expectedProjectPath?: string
  turnId: string
  messageId: string
  worktreeCreated?: (path: string) => void
  materializedWorktree?: MaterializedDraftWorktree
}

function assertUnsentFirstTurn(task: AgentSession, prepared: PreparedPrompt, selected: AgentSession) {
  const original = selected.messages.find((message) => message.id === prepared.messageId)
  const stored = task.messages.find((message) => message.id === prepared.messageId)
  const turn = task.turns.at(-1)
  const attachments = original?.attachments ?? []
  if (
    turn?.id !== prepared.turnId ||
    turn.status !== 'running' ||
    turn.provider_turn_started ||
    !original || !stored || stored.turn_id !== turn.id || stored.role !== 'user' ||
    stored.content !== original.content ||
    (stored.attachments?.length ?? 0) !== attachments.length ||
    attachments.some((file, index) => {
      const saved = stored.attachments?.[index]
      return !saved || file.path !== saved.path || file.mention !== saved.mention ||
        (file.session_id ?? null) !== (saved.session_id ?? null)
    })
  ) throw new PreparedTaskChangedError('The new task changed before its prompt was sent.')
}

function matchesMaterializedWorktree(actual: MaterializedWorktree, expected: MaterializedWorktree) {
  return actual.path === expected.path &&
    (actual.branch ?? null) === (expected.branch ?? null) &&
    (actual.baseBranch ?? null) === (expected.baseBranch ?? null) &&
    !actual.adoptedBy && !actual.borrowed
}

function assertPromptTarget(selected: AgentSession, task: AgentSession, prepared?: PreparedPrompt) {
  const expectedWorkspace = selected.workspace ?? { kind: 'local' }
  const currentWorkspace = task.workspace ?? { kind: 'local' }
  const samePreparedWorktree = expectedWorkspace.kind === 'newWorktree' &&
    currentWorkspace.kind === 'worktree' && prepared?.materializedWorktree &&
    matchesMaterializedWorktree(currentWorkspace, prepared.materializedWorktree.workspace)
  if (
    task.id !== selected.id ||
    (task.side_chat_of ?? null) !== (selected.side_chat_of ?? null) ||
    task.project_id !== selected.project_id ||
    !!task.incognito !== !!selected.incognito ||
    (expectedWorkspace.kind !== currentWorkspace.kind && !samePreparedWorktree) ||
    (expectedWorkspace.kind === 'worktree' && currentWorkspace.kind === 'worktree' &&
      (expectedWorkspace.path !== currentWorkspace.path ||
        (expectedWorkspace.branch ?? null) !== (currentWorkspace.branch ?? null))) ||
    (expectedWorkspace.kind === 'newWorktree' && currentWorkspace.kind === 'newWorktree' &&
      (expectedWorkspace.baseBranch ?? null) !== (currentWorkspace.baseBranch ?? null))
  )
    throw new Error('The task workspace changed. Reload the task before sending.')
  if ((selected.history_generation ?? 0) !== (task.history_generation ?? 0))
    throw new Error('Task history changed. Reload the task before sending.')
  if (!sameSessionRuntimeOptions(selected, task))
    throw new Error('Task settings changed. Reload the task before sending.')
  if (task.archived_at != null || (task.workspace?.kind === 'worktree' && task.workspace.adoptedBy))
    throw new Error('This task cannot be resumed in its current workspace.')
}

export function needsFollowUpQueue(task: AgentSession) {
  return ['connecting', 'working', 'waiting', 'background'].includes(task.status)
}

// Queueing bypasses submitPrompt. Validate the task the user was composing
// against before using fresh status to choose a direct send, follow-up or steer.
export async function loadComposerTarget(client: WakuClient, selected: AgentSession, steer = false) {
  const reply = await client.request({ type: 'hydrateSession', sessionId: selected.id })
  if (reply.type !== 'session' || !reply.session) throw new Error('Could not load the task.')
  assertPromptTarget(selected, reply.session)
  const expected = selected.turns.at(-1)
  if (steer && expected?.status === 'running') {
    const current = reply.session.turns.at(-1)
    if (current?.id !== expected.id || current?.status !== 'running')
      throw new Error('The active turn changed. Review the task before steering.')
  }
  return reply.session
}

// Existing local tasks share the queue's identity-only recovery journal.
// Keep the receipt until the composer has saved its cleared or newer draft.
export async function sendLocalComposerPrompt(
  client: WakuClient,
  task: AgentSession,
  text: string,
  observe: () => Promise<void>,
  attachments: MessageAttachment[],
  annotations: AnnotationSubmission | undefined,
  assertConnection: () => void,
  record: (taskId: string, messageId: string) => void,
  continuing = false,
) {
  let receipt: string | undefined
  await sendPrompt(
    client, task, text, observe, undefined, undefined, attachments, false, undefined,
    annotations, assertConnection,
    task.incognito ? undefined : ({ taskId, messageId }) => {
      record(taskId, messageId)
      receipt = messageId
    },
    false, false, continuing,
  )
  return receipt
}

export function sendRemotePrompt(
  client: WakuClient,
  task: AgentSession,
  text: string,
  observe: () => Promise<void>,
  attachments: MessageAttachment[],
  annotations: AnnotationSubmission | undefined,
  assertConnection: () => void,
  prepared?: PreparedPrompt,
  beforePrompt?: BeforePrompt,
  continuing = false,
) {
  return sendPrompt(client, task, text, observe, undefined, prepared, attachments, false, undefined, annotations, assertConnection, beforePrompt, false, false, continuing)
}

export function canResumeCleanup(task: AgentSession) {
  const turn = task.turns.at(-1)
  return !turn || turn.status === 'failed' ||
    (turn.status === 'interrupted' && turn.interruption === 'you')
}

export function recoveryQueueSignature(task: AgentSession, message: QueuedMessage) {
  return JSON.stringify([
    task.project_id, task.history_generation ?? 0, task.turns.at(-1)?.id,
    task.provider, task.model, task.reasoning_effort, message,
  ])
}

async function submitPrompt(
  client: WakuClient,
  selected: AgentSession,
  text: string,
  observe: () => Promise<void>,
  followUp?: QueuedMessage,
  prepared?: PreparedPrompt,
  attachments: MessageAttachment[] = [],
  rewindReplacement = false,
  replacementIdentity?: { turnId: string; messageId: string },
  annotations?: AnnotationSubmission,
  assertConnection?: () => void,
  beforePrompt?: BeforePrompt,
  temporaryQueue = false,
  explicitDispatch: boolean | 'manual' | 'employee' | (RepairReceipt & { signature: string }) = false,
  continuing: boolean | 'settled' = false,
  rotatedBoss = false,
) {
  const review = continuing === true && text === counselReviewPrompt
  if (continuing && (followUp || prepared || rewindReplacement || attachments.length || annotations || (!review && text !== continuePrompt)))
    throw new Error('Invalid continuation.')
  if (rewindReplacement && (!replacementIdentity?.turnId || !replacementIdentity.messageId))
    throw new Error('The replacement message identity is unavailable.')
  const body = followUp
    ? text.trim()
    : [text.trim(), attachments.map(attachmentPromptToken).join(' ')].filter(Boolean).join(' ')
  const prompt = annotations
    ? `${annotations.providerPrefix}${annotations.providerBody ?? body}`.trimEnd()
    : body
  if (!prompt) throw new Error('Enter a message first.')
  const hydrated = await client.request({ type: 'hydrateSession', sessionId: selected.id })
  if (hydrated.type !== 'session' || !hydrated.session) throw new Error('Could not load the task.')
  let task = hydrated.session
  if (rewindReplacement) assertRewindSendMatches(selected, task, true)
  assertPromptTarget(selected, task, prepared)
  // Only the prepared first turn owns permission to create a checkout.
  // Older sessions can still carry the original draft intent after a restart.
  if (!prepared && task.workspace?.kind === 'newWorktree') {
    task = await recoverAssignedWorkspace(client, task, assertConnection)
    selected = { ...selected, workspace: task.workspace }
    assertPromptTarget(selected, task)
  }
  if (review) await checkReview(client, selected, task)
  const continuation = continuing && !review ? checkContinuation(selected, task, continuing === 'settled') : undefined
  const parked = continuation?.queued
  const resend = continuation?.resend
  // The hydrated message already contains expanded atoms, annotations and
  // attachment mentions. Never rebuild it from the bounded transcript preview.
  const original = resend && JSON.stringify(resend)
  if (!prepared && needsFollowUpQueue(task))
    throw new Error('The task started running. Review the task before sending again.')
  if (prepared) assertUnsentFirstTurn(task, prepared, selected)
  function checkCarriedPrompt(latest: AgentSession) {
    const turn = latest.turns.at(-1)
    const first = latest.queued_messages?.find(item =>
      (!item.source || item.source === 'user') && !queuedMessageIsManagedGoal(item))
    if (!followUp || followUp.hidden || !latest.boss_managed || latest.planning ||
      latest.incognito || latest.quarantined || latest.status !== 'idle' ||
      (turn && turn.status !== 'completed') || turn?.id !== selected.turns.at(-1)?.id ||
      latest.messages.some(message => message.id === followUp.id) ||
      JSON.stringify(first) !== JSON.stringify(followUp))
      throw new Error('The queued Boss follow-up changed. Check the conversation before retrying.')
  }
  function checkQueuedSend(latest: AgentSession) {
    const turn = latest.turns.at(-1)
    const saved = latest.queued_messages?.find(item => item.id === followUp?.id)
    const employee = explicitDispatch === 'employee'
    if (typeof explicitDispatch === 'object') {
      const first = latest.queued_messages?.find(item =>
        (!item.source || item.source === 'user') && !queuedMessageIsManagedGoal(item))
      if (latest.status !== 'idle' || turn?.status !== 'completed' || !followUp?.durable ||
          !first || first.id !== followUp.id ||
          recoveryQueueSignature(latest, first) !== explicitDispatch.signature ||
          JSON.stringify(latest.workspace ?? { kind: 'local' }) !== explicitDispatch.checkout)
        throw new Error('The recovered checkout or queue changed. Review the task before sending.')
    }
    // Older desktop versions stored ordinary prompts on the session. Only an
    // explicit send after Stop can resume these without a durable queue receipt.
    if (!followUp || (employee ? followUp.durable : !followUp.durable && !userStopped(latest)) ||
      followUp.hidden || (followUp.source && followUp.source !== 'user') ||
      !!latest.boss_managed !== employee || latest.incognito || latest.quarantined || latest.planning ||
      !['idle', 'failed'].includes(latest.status) || turn?.id !== selected.turns.at(-1)?.id ||
      (turn?.status !== 'completed' && !canResumeCleanup(latest)) ||
      latest.messages.some(item => item.id === followUp.id) ||
      JSON.stringify(saved) !== JSON.stringify(followUp))
      throw new Error('The queued prompt or task changed. Check the queue before sending.')
  }
  if (typeof explicitDispatch !== 'boolean') checkQueuedSend(task)
  else if (rotatedBoss) checkCarriedPrompt(task)
  else if (
    followUp &&
    ((temporaryQueue
      ? !task.incognito || followUp.durable
      : !task.queued_messages?.some((item) => item.id === followUp.id && item.durable)) ||
      (explicitDispatch
        ? !canResumeCleanup(task) || task.turns.at(-1)?.id !== selected.turns.at(-1)?.id ||
          task.history_generation !== selected.history_generation || task.quarantined
        : task.turns.at(-1)?.status !== 'completed'))
  )
    throw new Error('This follow-up is no longer ready to send.')
  const catalog = await client.request({ type: 'loadTaskState' })
  if (catalog.type !== 'taskState') throw new Error('Could not load the task project.')
  const project = (rotatedBoss ? undefined : catalog.projects.find((item) => item.id === task.project_id)) ??
    await managedProject(client, task, () => {
      assertConnection?.()
      return client.connected
    }, rotatedBoss ? 'boss' : undefined)
  if (!project) throw new Error('The task project is unavailable.')
  if (typeof explicitDispatch === 'object' &&
      (project.path !== explicitDispatch.projectPath || project.kind === 'friends'))
    throw new Error('The recovered project moved. Review the task before sending.')
  if (prepared?.expectedProjectPath !== undefined &&
      (project.path !== prepared.expectedProjectPath || project.kind === 'friends'))
    throw new PreparedTaskChangedError('The project checkout changed before the prompt was sent.')
  if (prepared?.materializedWorktree && prepared.materializedWorktree.projectPath !== project.path)
    throw new Error('The project checkout changed after the worktree was created.')
  const lastTurn = task.turns.at(-1)?.turn_count ?? task.turns.length
  const turnCount = prepared ? lastTurn : lastTurn + 1
  if (task.workspace?.kind === 'newWorktree') {
    if (isProjectlessPath(project.path, catalog.projectlessRoot))
      throw new Error('A projectless task cannot create a Git worktree.')
    if (!prepared || task.turns.length !== 1 || task.provider_cursor)
      throw new PreparedTaskChangedError('The task needs its original checkout before sending.')
    task = prepared.materializedWorktree
      ? { ...task, workspace: prepared.materializedWorktree.workspace }
      : await createDraftWorktree(client, task, project.path, assertConnection, prepared?.worktreeOptions)
    if (task.workspace?.kind !== 'worktree') throw new Error('The worktree is unavailable.')
    const worktree = task.workspace
    if (prepared) prepared.materializedWorktree = { workspace: worktree, projectPath: project.path }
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
      taskEnvironment(canonical) !== taskEnvironment(selected) ||
      canonical.workspace?.kind !== 'worktree' ||
      !matchesMaterializedWorktree(canonical.workspace, worktree)
    )
      throw new Error(`The task changed while its worktree was created at ${worktree.path}.`)
    task = reconcileSavedSession(task, canonical)
  } else {
    const restored = await ensurePromptWorkspace(
      client, task, project.path, catalog.projectlessRoot,
      Math.max(0, turnCount - 1), assertConnection,
    )
    if (restored) {
      selected = { ...selected, workspace: restored.workspace }
      const latest = await loadComposerTarget(client, restored)
      if (latest.status !== task.status || latest.turns.at(-1)?.id !== task.turns.at(-1)?.id ||
          latest.turns.at(-1)?.status !== task.turns.at(-1)?.status)
        throw new Error('The task changed during workspace restoration. Reopen it before sending.')
      task = latest
      assertConnection?.()
      reportRecreatedWorktree(client, task.id)
    }
  }
  const cwd = task.workspace?.kind === 'worktree' ? task.workspace.path : project.path
  const mentionCwd = selected.workspace?.kind === 'newWorktree' ? project.path : cwd
  const move = task.workspace_move ?? (task.workspace?.kind === 'worktree' && task.workspace_moved_from
    ? { from: task.workspace_moved_from, to: cwd, projectSwitch: false }
    : null)
  // A project switch followed by a worktree move leaves both notices
  // pending. Direct the provider from its original checkout to the final one.
  let providerMove = move
  if (move && move.to !== cwd) {
    if (!move.projectSwitch || task.workspace?.kind !== 'worktree' ||
        move.to !== project.path || task.workspace_moved_from !== project.path)
      throw new Error('The task moved again. Reopen it before sending.')
    providerMove = { ...move, to: cwd }
  }
  const expanded = resend?.content ?? expandKnownComposerWorkItems(client, mentionCwd, prompt)
  const providerPrompt = providerMove ? moveNotice(providerMove) + '\n\n' + expanded : expanded
  if (selected.workspace?.kind === 'newWorktree') copyComposerWorkItems(client, mentionCwd, cwd)
  const attached = await client.request({ type: 'attachSession' }, task.id)
  if (attached.type !== 'sessionRuntime') throw new Error('Could not attach to the task.')
  let runtimeId = attached.runtimeId
  if (runtimeId && move?.projectSwitch) {
    // A turn running during the move was allowed to settle in its old checkout.
    assertConnection?.()
    const closed = await client.request({ type: 'closeSession' }, task.id, runtimeId)
    if (closed.type !== 'ack') throw new Error('Could not close the previous project runtime.')
    runtimeId = null
  }
  assertConnection?.()
  if (capturesGitCheckpoints(client, task)) {
    try {
      const checkpoint = await client.request({
        type: 'workspace',
        operation: {
          type: 'captureTurnStart',
          cwd,
          session_id: task.id,
          turn_count: turnCount,
          history_generation: task.history_generation ?? 0,
        },
      })
      if (checkpoint.type !== 'workspace' || checkpoint.result.type !== 'ack')
        throw new Error('The daemon returned an invalid workspace response.')
    } catch (cause) {
      // As in the Rust client, a failed snapshot warns without blocking delivery.
      assertConnection?.()
      reportPromptWarning(client, task.id, {
        key: 'errors.capture_pre_turn_checkpoint',
        error: cause instanceof Error ? cause.message : String(cause),
      })
    }
  }
  async function recheckRewindHistory(checkCursor: boolean) {
    if (!rewindReplacement) return
    const latest = await client.request({ type: 'hydrateSession', sessionId: selected.id })
    if (latest.type !== 'session' || !latest.session)
      throw new Error('Could not check the task after the rewind.')
    assertRewindSendMatches(selected, latest.session, checkCursor)
  }
  await recheckRewindHistory(true)
  if (!runtimeId) runtimeId = await startTaskRuntime(client, task, cwd, assertConnection)
  // The daemon owns the durable prompt projection; the matching IDs let all
  // clients recognize the same message and turn when its event is delivered.
  await observe()
  if (explicitDispatch === 'employee') await checkManagedQueue(client, selected, 'employee')
  if (typeof explicitDispatch === 'object') {
    assertConnection?.()
    const [latest, owner] = await Promise.all([
      loadComposerTarget(client, selected),
      client.request({ type: 'loadTaskState' }),
    ])
    if (owner.type !== 'taskState' || !owner.projects.some(row =>
      row.id === selected.project_id && row.path === explicitDispatch.projectPath && row.kind !== 'friends',
    )) throw new Error('The recovered project moved. Review the task before sending.')
    checkQueuedSend(latest)
  } else if (typeof explicitDispatch === 'string')
    checkQueuedSend(await loadComposerTarget(client, selected))
  if (rotatedBoss) checkCarriedPrompt(await loadComposerTarget(client, task))
  await recheckRewindHistory(false)
  if (review) {
    assertConnection?.()
    await checkReview(client, selected, await loadComposerTarget(client, selected))
  } else if (continuing) {
    const latest = checkContinuation(selected, await loadComposerTarget(client, selected), continuing === 'settled')
    if (JSON.stringify(latest.resend) !== original)
      throw new Error('The original message changed. Review the task before continuing.')
  }
  // The original message ID retires a hidden queue entry even when it is non-durable.
  const queued = parked ?? followUp
  if (prepared) {
    // Attaching or starting the runtime may outlive another client's first send.
    assertConnection?.()
    const [latest, owner] = await Promise.all([
      loadComposerTarget(client, task),
      prepared.expectedProjectPath === undefined ? null : client.request({ type: 'loadTaskState' }),
    ])
    if (owner && (owner.type !== 'taskState' || !owner.projects.some((row) =>
      row.id === task.project_id && row.path === prepared.expectedProjectPath && row.kind !== 'friends',
    ))) throw new PreparedTaskChangedError('The project checkout changed before the prompt was sent.')
    assertUnsentFirstTurn(latest, prepared, selected)
  }
  let response
  const messageId =
    replacementIdentity?.messageId ?? prepared?.messageId ?? queued?.id ?? crypto.randomUUID()
  const turnId = replacementIdentity?.turnId ?? prepared?.turnId ?? crypto.randomUUID()
  const configuration = queued?.configuration ?? promptConfigurationForSession(task)
  const stored = resend ?? queued
  const presentation = stored
    ? {
        content: stored.content,
        displayContent: stored.display_content ?? null,
        atoms: stored.atoms ?? [],
        fromDurableQueue: !!queued?.durable && !temporaryQueue,
      }
    : attachments.length || annotations || providerPrompt !== prompt
      ? {
          content: prompt,
          displayContent: annotations?.bubble ?? text.trim(),
          atoms: annotations?.atoms ?? [],
          fromDurableQueue: false,
        }
      : null
  assertConnection?.()
  if (beforePrompt && (task.incognito || task.project_id !== selected.project_id))
    throw new Error('The task changed before submission.')
  beforePrompt?.({ taskId: task.id, turnId, messageId })
  if (resend) recordRetry(task, resend, messageId)
  const hidden = resend ? !!resend.hidden : !!continuing
  const accepted = promptSubmitted(client, task.id, { messageId, turnId, hidden }, !!prepared)
  try {
    response = await client.request(
      rewindReplacement
        ? {
            type: 'rewindReplacementPrompt',
            configuration,
            prompt: providerPrompt,
            turnId,
            messageId,
            attachments,
            presentation,
            historyGeneration: selected.history_generation ?? 0,
            metadataRevision: selected.metadata_revision ?? 0,
            expectedTurns: selected.turns.map((turn) => turn.id),
            projectId: selected.project_id,
            workspace: selected.workspace ?? { kind: 'local' },
            cwd,
          }
        : {
            type: 'promptWithConfiguration',
            configuration,
            prompt: providerPrompt,
            turnId,
            messageId,
            hidden,
            attachments: stored?.attachments ?? attachments,
            presentation,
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
  if (response.type !== 'ack') {
    if (temporaryQueue || beforePrompt)
      throw new PromptDeliveryUncertainError(
        'The daemon did not acknowledge the message. It may have been accepted; check the task before sending again.',
        messageId,
      )
    throw new Error('The daemon did not acknowledge the message.')
  }
  accepted()
  if (move) {
    // Keep the provider notice pending on uncertain delivery. Once acknowledged,
    // consume it through the same detail-save path as the Rust desktop.
    try {
      const latest = await client.request({ type: 'hydrateSession', sessionId: task.id })
      const current = latest.type === 'session' ? latest.session : null
      if (current?.id === task.id && current.project_id === task.project_id &&
          // Accepting the prompt can advance metadata by one revision. Only
          // accept that change when the exact submitted turn is persisted.
          (current.metadata_revision === task.metadata_revision ||
            (current.metadata_revision === (task.metadata_revision ?? 0) + 1 &&
              current.messages.some(row => row.id === messageId && row.turn_id === turnId && row.role === 'user'))) &&
          current.history_generation === task.history_generation &&
          (current.workspace?.kind === 'worktree' ? current.workspace.path : project.path) === cwd &&
          (current.workspace_moved_from ?? null) === (task.workspace_moved_from ?? null) &&
          (task.workspace_move
            ? current.workspace_move?.from === move.from && current.workspace_move.to === move.to &&
              !!current.workspace_move.projectSwitch === !!move.projectSwitch &&
              !!current.workspace_move.crossRepo === !!move.crossRepo
            : !current.workspace_move)) {
        await client.request({
          type: 'saveTaskState',
          projects: [],
          liveSessionIds: [task.id],
          sessions: [{ ...current, workspace_move: null, workspace_moved_from: null }],
          sessionTails: [],
        })
      }
    } catch {
      // The prompt is already accepted. A later send can repeat the notice.
    }
  }
}

import {
  attachmentPromptToken,
  observedLanding,
  type AgentSession,
  type MessageAttachment,
  type WakuClient,
} from '@waku/client'
import { beginGitOperation, gitPanelFor, requireClearGitJournal, watchGitCheckout } from './git-operation'
import { pendingLandingConflict } from './git-landing-recovery'
import { invalidateCheckout } from './workspace-invalidation'
import { inspectMessageRewind, type RewindTarget } from './rewind-preflight'

export type PendingRewind = {
  version: 1
  target: RewindTarget
  prompt: string
  attachments: MessageAttachment[]
  phase: 'rewinding' | 'rewound' | 'sending'
  replacement?: { turnId: string; messageId: string }
}

export type RewindOutcome =
  | { kind: 'complete'; session: AgentSession; warning: string | null }
  | { kind: 'uncertain'; phase: PendingRewind['phase']; message: string }

/** Keep provider and filesystem error details in the current view only. */
export function rewindRecoveryNotice(phase: PendingRewind['phase'], error?: string | null) {
  if (error) return error
  switch (phase) {
    case 'rewinding':
      return 'The rewind may have completed. The replacement message was not sent.'
    case 'rewound':
      return 'The task was rewound. The replacement message was not sent.'
    case 'sending':
      return 'The task was rewound. The replacement message may have been sent.'
  }
}

function validAttachment(value: unknown): value is MessageAttachment {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return false
  const attachment = value as Record<string, unknown>
  return (
    typeof attachment.path === 'string' &&
    typeof attachment.mention === 'string' &&
    typeof attachment.name === 'string' &&
    typeof attachment.is_dir === 'boolean' &&
    typeof attachment.is_image === 'boolean' &&
    ['blob_reference', 'pasted_text_preview', 'session_id'].every(
      (field) => attachment[field] == null || typeof attachment[field] === 'string',
    )
  )
}

function validTarget(value: unknown, taskId: string): value is RewindTarget {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return false
  const target = value as Record<string, unknown>
  return (
    target.taskId === taskId &&
    typeof target.messageId === 'string' &&
    target.messageId.length > 0 &&
    typeof target.turnId === 'string' &&
    target.turnId.length > 0 &&
    typeof target.cwd === 'string' &&
    target.cwd.length > 0 &&
    Number.isSafeInteger(target.turnCount) &&
    (target.turnCount as number) > 0 &&
    Number.isSafeInteger(target.historyGeneration) &&
    (target.historyGeneration as number) >= 0
  )
}

export function rewindMessageVersion(message: AgentSession['messages'][number]): string {
  return JSON.stringify([
    message.content,
    message.display_content ?? null,
    message.atoms ?? [],
    message.attachments ?? [],
  ])
}

/** A recorded message proves a transcript write, not provider delivery. */
export async function inspectRewindReplacement(
  client: WakuClient,
  pending: PendingRewind,
): Promise<'recorded' | 'not-observed'> {
  if (pending.phase !== 'sending' || !pending.replacement) return 'not-observed'
  const response = await client.request({
    type: 'hydrateSession',
    sessionId: pending.target.taskId,
  })
  if (
    response.type !== 'session' ||
    !response.session ||
    response.session.id !== pending.target.taskId ||
    (response.session.history_generation ?? 0) !== pending.target.historyGeneration + 1
  )
    return 'not-observed'
  const { turnId, messageId } = pending.replacement
  const expectedContent = [
    pending.prompt.trim(),
    pending.attachments.map(attachmentPromptToken).join(' '),
  ]
    .filter(Boolean)
    .join(' ')
  const attachmentIdentity = (attachments: MessageAttachment[]) =>
    JSON.stringify(
      attachments.map((item) => [
        item.path,
        item.mention,
        item.name,
        item.is_dir,
        item.is_image,
        item.blob_reference ?? null,
        item.pasted_text_preview ?? null,
        item.session_id ?? null,
      ]),
    )
  const expectedAttachments = attachmentIdentity(pending.attachments)
  return response.session.messages.some(
    (message) =>
      message.id === messageId &&
      message.turn_id === turnId &&
      message.role === 'user' &&
      !message.hidden &&
      message.content === expectedContent &&
      attachmentIdentity(message.attachments ?? []) === expectedAttachments,
  )
    ? 'recorded'
    : 'not-observed'
}

/** Keep an edited prompt and fence retries across the two daemon operations. */
export function createRewindWorkflow(storage: Storage, scope: string) {
  const active = new Set<string>()
  const prefix = `goddard.one.rewind.v1:${encodeURIComponent(scope)}:`
  const key = (taskId: string) => prefix + taskId

  function pending(taskId: string): PendingRewind | null {
    const raw = storage.getItem(key(taskId))
    if (raw === null) return null
    let value: unknown
    try {
      value = JSON.parse(raw)
    } catch {
      throw new Error('The saved rewind state is invalid; inspect the task before continuing.')
    }
    if (!value || typeof value !== 'object')
      throw new Error('The saved rewind state is invalid; inspect the task before continuing.')
    const record = value as Partial<PendingRewind>
    if (
      record.version !== 1 ||
      !validTarget(record.target, taskId) ||
      typeof record.prompt !== 'string' ||
      !Array.isArray(record.attachments) ||
      !record.attachments.every(validAttachment) ||
      !['rewinding', 'rewound', 'sending'].includes(record.phase ?? '') ||
      (record.replacement !== undefined &&
        (!record.replacement ||
          typeof record.replacement !== 'object' ||
          typeof record.replacement.turnId !== 'string' ||
          typeof record.replacement.messageId !== 'string' ||
          !record.replacement.turnId ||
          !record.replacement.messageId))
    )
      throw new Error('The saved rewind state is invalid; inspect the task before continuing.')
    return record as PendingRewind
  }

  function writeRecord(taskId: string, expected: string | null, record: PendingRewind) {
    const recordKey = key(taskId)
    if (storage.getItem(recordKey) !== expected)
      throw new Error('The saved rewind changed. Inspect the task before continuing.')
    const raw = JSON.stringify(record)
    storage.setItem(recordKey, raw)
    if (storage.getItem(recordKey) !== raw)
      throw new Error('Could not verify the saved rewind edit.')
    return raw
  }

  async function execute(
    client: WakuClient,
    target: RewindTarget,
    prompt: string,
    originalMessageVersion: string,
    send: (
      session: AgentSession,
      prompt: string,
      attachments: MessageAttachment[],
      replacement: { turnId: string; messageId: string },
      assertReady: () => void,
    ) => Promise<void>,
    current: () => boolean = () => true,
    git: { daemon: string; remoteScope?: string } = { daemon: 'local' },
  ): Promise<RewindOutcome> {
    if (!client.checkedRewindAvailable)
      throw new Error('This daemon does not support checked rewind.')
    if (active.has(target.taskId) || pending(target.taskId))
      throw new Error(
        'A rewind is already pending for this task. Inspect the task before retrying.',
      )
    // The rewind journal belongs to a transport. Git locks belong to a
    // checkout, which may be shared by other tasks on the same daemon.
    const { taskId, cwd } = target
    const checkout = JSON.stringify([git.daemon, cwd])
    const finish = beginGitOperation(checkout)
    if (!finish) throw new Error('Another Git operation is still running.')
    let visit: ReturnType<typeof watchGitCheckout> | undefined
    let panel: ReturnType<typeof gitPanelFor>
    active.add(taskId)
    try {
      visit = watchGitCheckout(client, current)
      const prepared = await inspectMessageRewind(client, target)
      if (!visit.current()) throw new Error('The selected task changed.')
      if (!client.checkedRewindAvailable)
        throw new Error('This daemon does not support checked rewind.')
      if (prepared.task.incognito) throw new Error('Rewinding incognito tasks is not available.')
      if (rewindMessageVersion(prepared.message) !== originalMessageVersion)
        throw new Error(
          'The original message changed. Cancel and reopen the edit before rewinding.',
        )
      const tip = prepared.task.turns.at(-1)
      if (!tip) throw new Error('The task history changed. Refresh before rewinding.')
      const attachments = prepared.message.attachments ?? []
      if (!prompt.trim() && !attachments.length) throw new Error('Enter a message first.')
      const replacement = { turnId: crypto.randomUUID(), messageId: crypto.randomUUID() }
      let record: PendingRewind = {
        version: 1,
        target,
        prompt,
        attachments,
        phase: 'rewinding',
        replacement,
      }
      const assertReady = () => {
        if (!visit?.current()) throw new Error('The selected task changed. Review the saved edit.')
        if (!client.checkedRewindAvailable)
          throw new Error('This daemon does not support checked rewind. Review the saved edit.')
        requireClearGitJournal(storage, checkout)
        const landing = observedLanding(client, taskId, cwd)
        if (
          storage.getItem('goddard.one.legacy-landing:' + checkout) !== null ||
          (landing && landing.phase !== 'known') ||
          landing?.job?.state === 'queued' ||
          landing?.job?.state === 'running' ||
          pendingLandingConflict(storage, landing, git.daemon, cwd, taskId, git.remoteScope, client)
        ) throw new Error('Check the checkout and pending Git operations.')
      }
      const mounted = gitPanelFor(checkout)
      if (mounted && !mounted.available()) throw new Error('Another Git operation needs attention.')
      assertReady()
      panel = mounted
      panel?.changing(true)
      let raw = writeRecord(target.taskId, null, record)
      let session: AgentSession
      let warning: string | null
      try {
        const response = await client.request(
          {
            type: 'rewindSessionToMessageChecked',
            turnCount: target.turnCount,
            turnId: target.turnId,
            tipTurnId: tip.id,
            historyGeneration: target.historyGeneration,
            metadataRevision: prepared.task.metadata_revision ?? 0,
            provider: prepared.task.provider,
            cwd: prepared.cwd,
            message: prepared.message,
          },
          target.taskId,
          undefined,
          { timeoutMs: null },
        )
        if (
          response.type !== 'sessionRewound' ||
          !response.session ||
          response.session.id !== target.taskId ||
          (response.session.history_generation ?? 0) !== target.historyGeneration + 1
        )
          throw new Error('The daemon did not confirm the expected rewind.')
        session = response.session
        warning = response.cleanupWarning ?? null
      } catch (cause) {
        return {
          kind: 'uncertain',
          phase: 'rewinding',
          message: cause instanceof Error ? cause.message : 'Could not confirm the rewind.',
        }
      } finally {
        // The daemon may have restored files even if its acknowledgement was lost.
        invalidateCheckout(client, cwd, taskId)
      }
      try {
        record = { ...record, phase: 'rewound' }
        raw = writeRecord(target.taskId, raw, record)
        assertReady()
        record = { ...record, phase: 'sending' }
        raw = writeRecord(target.taskId, raw, record)
        await send(session, prompt, attachments, replacement, assertReady)
        if (storage.getItem(key(target.taskId)) !== raw)
          throw new Error('The saved rewind changed. Inspect the task before continuing.')
        storage.removeItem(key(target.taskId))
        if (storage.getItem(key(target.taskId)) !== null)
          throw new Error('Could not clear the saved rewind edit.')
        return { kind: 'complete', session, warning }
      } catch (cause) {
        return {
          kind: 'uncertain',
          phase: record.phase,
          message:
            cause instanceof Error ? cause.message : 'Could not confirm the replacement message.',
        }
      }
    } finally {
      active.delete(taskId)
      visit?.stop()
      finish()
      panel?.changing(false)
    }
  }

  return {
    execute,
    pending,
    async restore<T>(
      taskId: string,
      expected: PendingRewind,
      apply: (record: PendingRewind) => Promise<T>,
    ): Promise<T> {
      if (active.has(taskId)) throw new Error('The rewind is still running.')
      const record = pending(taskId)
      if (!record) throw new Error('The saved rewind edit is unavailable.')
      if (JSON.stringify(record) !== JSON.stringify(expected))
        throw new Error('The saved rewind changed. Inspect the task again.')
      active.add(taskId)
      try {
        const result = await apply(record)
        if (JSON.stringify(pending(taskId)) !== JSON.stringify(record))
          throw new Error('The saved rewind changed while restoring the edit.')
        return result
      } finally {
        active.delete(taskId)
      }
    },
    clearAfterInspection: (taskId: string, expected: PendingRewind) => {
      if (active.has(taskId)) throw new Error('The rewind is still running.')
      const current = pending(taskId)
      if (!current || JSON.stringify(current) !== JSON.stringify(expected))
        throw new Error('The saved rewind changed. Inspect the task again.')
      storage.removeItem(key(taskId))
      if (storage.getItem(key(taskId)) !== null)
        throw new Error('Could not clear the saved rewind edit.')
    },
  }
}

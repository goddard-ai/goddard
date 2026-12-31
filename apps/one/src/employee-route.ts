import { employeePreviews } from './employee-preview'
import {
  attachmentPromptToken,
  type AgentSession,
  type BossIdentity,
  type MessageAttachment,
  type QueuedMessage,
  type WakuClient,
} from '@waku/client'
import type { AnnotationSubmission } from './annotation-submission'
import type { createFollowUpStore } from './follow-up-store'
import type { EmployeeRecipient } from './managed-identity'
import { employeeRoster, openManagedChat } from './managed-chats'
import { loadComposerTarget, needsFollowUpQueue, sendLocalComposerPrompt } from './send-prompt'

type Queue = Pick<
  ReturnType<typeof createFollowUpStore>,
  'enqueue' | 'enqueueSteer' | 'allowsComposerSend' | 'parkEmployee'
>

export type EmployeeRoute = {
  boss: BossIdentity
  employee: BossIdentity
  direct: boolean
  supportsSteer?: boolean
  reason?: string | null
  openSuccessor?: () => void
  choose: (direct: boolean) => void
  current: () => boolean
  queue: (id: string) => Promise<Queue | null>
  showBoss: () => void
  refresh: () => void
}

export function employeeControl(
  employee: Pick<EmployeeRecipient, 'reason' | 'successorId'>,
  task: Pick<AgentSession, 'workspace'>,
) {
  const adopter = task.workspace?.kind === 'worktree' ? task.workspace.adoptedBy : null
  return {
    reason:
      employee.reason ??
      (adopter ? "This employee's workspace has been taken over by another employee." : null),
    successorId: employee.successorId ?? adopter,
  }
}

const receipts = new WeakMap<
  WakuClient,
  Map<string, { prompt: string; delivery: string; id: string }>
>()

async function requestEmployee(
  client: WakuClient,
  taskId: string,
  id: string,
  prompt: string,
  delivery: 'queue' | 'interrupt',
) {
  const reply = await client.request(
    {
      type: 'employeeComposerPrompt',
      viewedEmployeeId: taskId,
      submissionId: id,
      prompt,
      delivery,
    },
    taskId,
  )
  if (reply.type !== 'boss' || reply.result.type !== 'saved')
    throw new Error('The daemon did not confirm the employee message.')
}

// A direct steer is dropped on explicit rejection. A daemon-queued steer
// already has an owner and the daemon parks it again without forwarding
// this event. Never retry an ambiguous result as a new submission.
async function parkRejectedSteer(
  client: WakuClient,
  route: EmployeeRoute,
  task: AgentSession,
  turnId: string,
  message: QueuedMessage,
  annotations: AnnotationSubmission | undefined,
  recover: (id: string) => void,
) {
  const { id, content: prompt } = message
  let attempted: string | undefined
  try {
    const roster = await employeeRoster(client)
    const active = roster.employees?.find((item) => item.sessionId === task.id)
    const control = roster.employeePromptControls?.[task.id]
    const latest = await loadComposerTarget(client, task)
    if (
      latest.messages.some((row) => row.id === id) ||
      latest.queued_messages?.some((row) => row.id === id)
    )
      return
    const turn = latest.turns.at(-1)
    if (
      !client.connected ||
      !active ||
      active.identity.id !== route.employee.id ||
      roster.identity.id !== route.boss.id ||
      control?.resumes ||
      employeeControl(control ?? {}, latest).reason != null ||
      !latest.boss_managed ||
      latest.quarantined ||
      latest.planning ||
      !turn ||
      turn.id !== turnId
    ) {
      recover(id)
      return
    }
    if (
      (turn.status === 'interrupted' || turn.status === 'failed') &&
      (latest.status === 'idle' || latest.status === 'failed')
    ) {
      // Queue admission would restart the stopped employee. A client-owned
      // follow-up stays parked until the user resumes, edits or removes it.
      const queue = await route.queue(task.id)
      if (!queue) throw new Error('The employee queue is unavailable.')
      await queue.parkEmployee(client, latest, message, annotations)
      return
    }
    if (
      !(turn.status === 'running' && needsFollowUpQueue(latest)) &&
      !(turn.status === 'completed' && latest.status === 'idle')
    ) {
      recover(id)
      return
    }
    // The previous receipt is bound to interrupt delivery. Queue admission
    // needs its own identity even though the prompt text is unchanged.
    attempted = crypto.randomUUID()
    await requestEmployee(client, task.id, attempted, prompt, 'queue')
  } catch {
    const pending = receipts.get(client)
    if (attempted && pending && !pending.has(task.id))
      pending.set(task.id, { id: attempted, prompt, delivery: 'queue' })
    recover(attempted ?? id)
    return
  }
  route.refresh()
}

export async function sendEmployeePrompt(
  client: WakuClient,
  route: EmployeeRoute,
  task: AgentSession,
  text: string,
  attachments: MessageAttachment[],
  steer: boolean,
  annotations: AnnotationSubmission | undefined,
  record: (owner: string, message: string, target: string) => void,
  recover?: (id: string) => void,
) {
  const current = () => client.connected && route.current()
  function check() {
    if (!current()) throw new Error('The employee conversation changed.')
  }
  check()
  const roster = await employeeRoster(client)
  check()
  const active = roster.employees?.find((item) => item.sessionId === task.id)
  const employee = active ?? roster.retiredEmployees?.find((item) => item.sessionId === task.id)
  if (
    !employee ||
    employee.identity.id !== route.employee.id ||
    roster.identity.id !== route.boss.id
  )
    throw new Error('The employee is no longer available.')
  if (route.direct) {
    const control = roster.employeePromptControls?.[task.id]
    if (!active && !control) throw new Error('The employee is no longer available.')
    const { reason } = employeeControl(control ?? {}, task)
    if (reason != null) throw new Error(reason)
    const body =
      annotations?.providerBody ??
      [text.trim(), ...attachments.map(attachmentPromptToken)].filter(Boolean).join(' ')
    const prompt = ((annotations?.providerPrefix ?? '') + body).trimEnd()
    if (!prompt.trim()) throw new Error('Enter a message first.')
    const delivery = steer ? 'interrupt' : 'queue'
    let pending = receipts.get(client)
    if (!pending) receipts.set(client, (pending = new Map()))
    const retry = pending.get(task.id)
    const id =
      retry?.prompt === prompt && retry.delivery === delivery ? retry.id : crypto.randomUUID()
    pending.set(task.id, { id, prompt, delivery })
    const turn = task.turns.at(-1)
    const turnId = turn?.status === 'running' ? turn.id : undefined
    const immediate =
      !needsFollowUpQueue(task) ||
      ((steer || task.status === 'background') && route.supportsSteer && turnId)
    const message: QueuedMessage = {
      id,
      content: prompt,
      ...(annotations?.atoms && { atoms: annotations.atoms }),
      display_content: annotations?.bubble ?? text.trim(),
      attachments,
      created_at: Math.floor(Date.now() / 1000),
    }
    const preview =
      recover && immediate && !control?.resumes && !task.incognito
        ? employeePreviews(client).start(
            client,
            task.id,
            message,
            () => {
              if (!pending.has(task.id)) pending.set(task.id, { id, prompt, delivery })
              recover(id)
            },
            steer && turnId
              ? () => {
                  void parkRejectedSteer(client, route, task, turnId, message, annotations, recover)
                }
              : undefined,
          )
        : undefined
    try {
      await requestEmployee(client, task.id, id, prompt, delivery)
    } catch (error) {
      preview?.cancel()
      throw error
    }
    preview?.accepted()
    if (pending.get(task.id)?.id === id) pending.delete(task.id)
    route.refresh()
    return
  }

  const opened = await openManagedChat(client, 'boss', task, current)
  if (!opened || opened.project.id !== route.boss.id)
    throw new Error('The Boss conversation changed.')
  // Open returns a list projection. Runtime options come from the hydrated
  // session, which may already be the successor of the cached Boss chat.
  const detail = await client.request({ type: 'hydrateSession', sessionId: opened.session.id })
  check()
  const boss = detail.type === 'session' ? detail.session : null
  if (
    !boss ||
    boss.id !== opened.session.id ||
    boss.project_id !== opened.project.id ||
    boss.archived_at != null ||
    !boss.boss_managed ||
    boss.incognito ||
    boss.planning ||
    boss.quarantined
  )
    throw new Error('The Boss conversation is unavailable.')
  const queue = await route.queue(boss.id)
  check()
  if (!queue?.allowsComposerSend(boss.id, client))
    throw new Error('Wait for Boss recovery before sending.')
  const reference: MessageAttachment = {
    name: employee.identity.name,
    path: '',
    mention: '',
    is_dir: false,
    is_image: false,
    session_id: task.id,
  }
  reference.mention = attachmentPromptToken(reference)
  const files = [...attachments, reference]
  let receipt: string | undefined
  if (needsFollowUpQueue(boss)) {
    receipt = steer
      ? await queue.enqueueSteer(boss, text, files, annotations, task.id)
      : await queue.enqueue(boss, text, files, annotations, task.id)
  } else {
    receipt = await sendLocalComposerPrompt(
      client,
      boss,
      text,
      async () => {},
      files,
      annotations,
      () => {
        check()
        if (!queue.allowsComposerSend(boss.id, client))
          throw new Error('The Boss conversation changed.')
      },
      (target, message) => record(task.id, message, target),
    )
  }
  if (current()) route.showBoss()
  return receipt
}

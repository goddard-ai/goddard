import { employeePreviews } from './employee-preview'
import {
  attachmentPromptToken,
  type AgentSession,
  type BossIdentity,
  type MessageAttachment,
  type WakuClient,
} from '@waku/client'
import type { AnnotationSubmission } from './annotation-submission'
import type { createFollowUpStore } from './follow-up-store'
import type { EmployeeRecipient } from './managed-identity'
import { employeeRoster, openManagedChat } from './managed-chats'
import { needsFollowUpQueue, sendLocalComposerPrompt } from './send-prompt'

type Queue = Pick<
  ReturnType<typeof createFollowUpStore>,
  'enqueue' | 'enqueueSteer' | 'allowsComposerSend'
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
    const immediate =
      !needsFollowUpQueue(task) ||
      ((steer || task.status === 'background') &&
        route.supportsSteer &&
        task.turns.at(-1)?.status === 'running')
    const preview =
      recover && immediate && !control?.resumes && !task.incognito
        ? employeePreviews(client).start(
            client,
            task.id,
            {
              id,
              content: prompt,
              display_content: annotations?.bubble ?? text.trim(),
              attachments,
              created_at: Math.floor(Date.now() / 1000),
            },
            () => {
              if (!pending.has(task.id)) pending.set(task.id, { id, prompt, delivery })
              recover(id)
            },
          )
        : undefined
    try {
      const reply = await client.request(
        {
          type: 'employeeComposerPrompt',
          viewedEmployeeId: task.id,
          submissionId: id,
          prompt,
          delivery,
        },
        task.id,
      )
      if (reply.type !== 'boss' || reply.result.type !== 'saved')
        throw new Error('The daemon did not confirm the employee message.')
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

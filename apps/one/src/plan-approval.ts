import { bossRequest, type AgentSession, type WakuClient } from '@waku/client'
import { proxy } from 'onyxia/valtio'
import { planHasContent, type PlanDocument } from './plan-document'

const defaultPrompt = 'The design is approved — finalize it and hand implementation to the boss.'

export function approvalPrompt(legacy: unknown) {
  const prompt = (legacy as { suggested_prompts?: Record<string, unknown> } | null)
    ?.suggested_prompts?.['approve-plan']
  return typeof prompt === 'string' && prompt.trim() && [...prompt.trim()].length <= 2000
    ? prompt.trim()
    : defaultPrompt
}

export function approvalSent(task: AgentSession, prompt: string) {
  const fold = (value: string) => value.trim().replace(/[A-Z]/g, (letter) => letter.toLowerCase())
  const expected = fold(prompt)
  const matches = (message: { display_content?: string | null; content: string }) =>
    fold(message.display_content ?? message.content) === expected
  return (
    task.queued_messages?.some(matches) ||
    task.messages.some((message) => message.role === 'user' && !message.hidden && matches(message))
  )
}

function approvalState() {
  return proxy({ pending: false, finalized: false, error: '', refresh: 0 })
}

// Retain in-flight requests across task switches without retaining preview text.
export function createPlanApprovals() {
  const clients = new WeakMap<WakuClient, Map<string, ReturnType<typeof approvalState>>>()
  const idle = approvalState()
  return (client: WakuClient | null, session: string | null, path: string | null) => {
    if (!client || !session || !path) return idle
    let sessions = clients.get(client)
    if (!sessions) clients.set(client, (sessions = new Map()))
    const key = JSON.stringify([session, path])
    let state = sessions.get(key)
    if (!state) sessions.set(key, (state = approvalState()))
    return state
  }
}

export async function finalizePlan(
  state: ReturnType<typeof approvalState>,
  client: WakuClient,
  session: string,
  path: string,
  document: PlanDocument | null,
  displayed: PlanDocument | null,
  refresh: number,
  reveal: () => void,
) {
  if (!client.connected || state.pending || state.finalized || refresh !== state.refresh) return
  if (
    !document ||
    !('reviewed' in document) ||
    document !== displayed ||
    !planHasContent(document)
  ) {
    state.refresh++
    reveal()
    return
  }
  state.pending = true
  state.error = ''
  try {
    const result = await bossRequest(client, {
      type: 'finalizePlan',
      planFile: path,
      reviewed: document.reviewed,
    })
    if (result.type === 'planRejected') {
      state.refresh++
      state.error = result.error.detail
    } else if (
      result.type === 'planFinalized' &&
      result.sessionId === session &&
      result.planFile === path
    ) {
      state.finalized = true
      return true
    } else {
      state.error = 'Unexpected daemon response.'
    }
  } catch (error) {
    state.error = error instanceof Error ? error.message : 'Could not finalize the plan.'
  } finally {
    state.pending = false
  }
}

export function emptyApprovalDraft(slot?: {
  dirty: boolean
  saving: boolean
  draft: {
    text?: string | null
    attachments?: readonly unknown[] | null
    annotations?: readonly unknown[] | null
  }
}) {
  return (
    !slot?.dirty &&
    !slot?.saving &&
    !slot?.draft.text?.trim() &&
    !slot?.draft.attachments?.length &&
    !slot?.draft.annotations?.length
  )
}

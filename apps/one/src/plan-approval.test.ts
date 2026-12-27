import { expect, test } from 'bun:test'
import type { AgentSession, Command, ResponsePayload, WakuClient } from '@waku/client'
import {
  approvalPrompt,
  approvalSent,
  createPlanApprovals,
  emptyApprovalDraft,
  finalizePlan,
} from './plan-approval'
import type { PlanDocument } from './plan-document'

const preview = {
  content: 'Design',
  reviewed: { ownerId: 'owner', planId: 'plan', contentDigest: 'digest' },
}
const success = {
  type: 'boss',
  result: { type: 'planFinalized', sessionId: 'session', planFile: 'plan.md', finalizedAt: 10 },
} as const

function fixture() {
  const calls: Command[] = []
  let resolve!: (response: ResponsePayload) => void
  let reveals = 0
  const client = {
    connected: true,
    request(command: Command) {
      calls.push(command)
      return new Promise<ResponsePayload>((done) => {
        resolve = done
      })
    },
  } as unknown as WakuClient
  const lookup = createPlanApprovals()
  const state = lookup(client, 'session', 'plan.md')
  return {
    client,
    lookup,
    calls,
    state,
    resolve: (response: ResponsePayload) => resolve(response),
    reveals: () => reveals,
    approve: (
      document: PlanDocument | null = preview,
      displayed: PlanDocument | null = preview,
      refresh = 0,
    ) =>
      finalizePlan(
        state,
        client,
        'session',
        'plan.md',
        document,
        displayed,
        refresh,
        () => reveals++,
      ),
  }
}

test('unseen, replaced, empty and unavailable previews only reveal the document', async () => {
  for (const document of [
    null,
    { error: 'missing' },
    { ...preview, content: '' },
    { ...preview, reviewed: { ...preview.reviewed, contentDigest: 'new' } },
  ]) {
    const f = fixture()
    await f.approve(
      document,
      document === null || 'error' in document || !document.content ? document : preview,
    )
    expect(f.reveals()).toBe(1)
    expect(f.calls).toEqual([])
    expect(f.state.refresh).toBe(1)
  }
  const f = fixture()
  await f.approve(preview, null)
  expect(f.reveals()).toBe(1)
  expect(f.calls).toEqual([])
})

test('finalize dispatch is bound to the displayed review and stays sealed across navigation', async () => {
  const f = fixture()
  const pending = f.approve()
  expect(f.lookup(f.client, 'session', 'plan.md').pending).toBe(true)
  expect(f.lookup({} as WakuClient, 'session', 'plan.md').pending).toBe(false)
  expect(f.lookup(f.client, 'other', 'plan.md').pending).toBe(false)
  expect(f.lookup(f.client, 'session', 'other.md').pending).toBe(false)
  await f.approve()
  f.resolve(success)
  expect(await pending).toBe(true)
  expect(await f.approve()).toBeUndefined()
  expect(f.state.finalized).toBe(true)
  expect(f.state.pending).toBe(false)
  expect(f.calls).toEqual([
    {
      type: 'boss',
      operation: { type: 'finalizePlan', planFile: 'plan.md', reviewed: preview.reviewed },
    },
  ])
})

test('rejection invalidates old callbacks and requires a fresh displayed review', async () => {
  const f = fixture()
  const pending = f.approve()
  f.resolve({
    type: 'boss',
    result: { type: 'planRejected', error: { kind: 'contentChanged', detail: 'Read again' } },
  })
  expect(await pending).toBeUndefined()
  expect(f.state.error).toBe('Read again')
  await f.approve()
  expect(f.calls).toHaveLength(1)
  const next = { content: 'updated', reviewed: { ...preview.reviewed, contentDigest: 'fresh' } }
  const retry = f.approve(next, next, 1)
  f.resolve(success)
  expect(await retry).toBe(true)
  expect(f.calls[1]).toMatchObject({ operation: { reviewed: next.reviewed } })
  expect(f.state.error).toBe('')
})

test('wrong-session reply unlocks the composer without retrying', async () => {
  const f = fixture()
  const pending = f.approve()
  f.resolve({ ...success, result: { ...success.result, sessionId: 'other' } })
  expect(await pending).toBeUndefined()
  expect(f.state.pending || f.state.finalized).toBe(false)
  expect(f.state.error).toBeTruthy()
  expect(f.calls).toHaveLength(1)
})

test('legacy approvals honor queued and visible user text, display overrides and preferences', () => {
  const prompt = approvalPrompt({ suggested_prompts: { 'approve-plan': '  Approve now ' } })
  const task = (role: string, hidden = false, display_content?: string) =>
    ({ messages: [{ role, hidden, content: ' APPROVE NOW ', display_content }] }) as AgentSession
  expect(approvalSent(task('user'), prompt)).toBe(true)
  expect(approvalSent(task('user', true), prompt)).toBe(false)
  expect(approvalSent(task('assistant'), prompt)).toBe(false)
  expect(approvalSent(task('user', false, 'other'), prompt)).toBe(false)
  expect(
    approvalSent(
      {
        ...task('assistant'),
        queued_messages: [{ content: 'other', display_content: prompt }],
      } as AgentSession,
      prompt,
    ),
  ).toBe(true)
  expect(approvalPrompt({ suggested_prompts: { 'approve-plan': ' ' } })).toBe(
    approvalPrompt(undefined),
  )
})

test('only an empty, settled draft permits the approval shortcut', () => {
  const slot = { dirty: false, saving: false, draft: {} }
  expect(emptyApprovalDraft(undefined)).toBe(true)
  expect(emptyApprovalDraft(slot)).toBe(true)
  expect(emptyApprovalDraft({ ...slot, dirty: true })).toBe(false)
  expect(emptyApprovalDraft({ ...slot, saving: true })).toBe(false)
  for (const draft of [{ text: 'continue' }, { attachments: [{}] }, { annotations: [{}] }])
    expect(emptyApprovalDraft({ ...slot, draft })).toBe(false)
})

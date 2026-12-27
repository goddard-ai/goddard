import { test, expect } from 'bun:test'
import type { WakuClient, MessageAttachment } from '@waku/client'
import type { createComposerDraftStore } from './composer-draft-store'
import { canStageWireframeFeedback, stageWireframeFeedback } from './wireframe-feedback'

function fixture() {
  let current = true
  const target = { id: 'task', incognito: false }
  const draft = {
    text: 'Unsent message',
    attachments: [{ name: 'existing' }] as MessageAttachment[],
  }
  const uploads: string[] = []
  const saved: string[] = []
  const store = {
    drafts: { task: { draft } },
    setAttachments(task: typeof target, items: MessageAttachment[]) {
      expect(task).toEqual(target)
      draft.attachments = items
    },
    async save(task: typeof target) {
      saved.push(task.id)
    },
  } as unknown as ReturnType<typeof createComposerDraftStore>
  const client = {
    connected: true,
    subscribeConnectionState() {
      return () => {}
    },
    async request(command: { type: string; bytes: string }) {
      expect(command.type).toBe('storeBlob')
      uploads.push(atob(command.bytes))
      return { type: 'blobStored', reference: 'waku-blob:' + command.bytes, path: 'stored.txt' }
    },
  } as unknown as WakuClient
  return {
    draft,
    uploads,
    saved,
    leave() {
      current = false
    },
    stage(text: string) {
      return stageWireframeFeedback(client, store, target, text, () => current)
    },
  }
}

test('wireframe notes append as pasted text and never submit or duplicate existing feedback', async () => {
  const f = fixture()
  await f.stage('  Feedback\n')
  await f.stage('Feedback')
  await f.stage('New note')
  expect(f.draft.text).toBe('Unsent message')
  expect(f.draft.attachments.map((item) => item.name)).toEqual([
    'existing',
    'wireframe-feedback.txt',
    'wireframe-feedback.txt',
  ])
  expect(f.draft.attachments[1].pasted_text_preview).toBe('Feedback')
  expect(f.saved).toEqual(['task', 'task'])
})

test('leaving during the attachment upload never changes a different composer', async () => {
  const f = fixture()
  const attachment = f.stage('Note')
  f.leave()
  await expect(attachment).rejects.toThrow('task changed')
  await expect(f.stage('Other')).rejects.toThrow('task changed')
  expect(f.uploads).toEqual(['Note'])
  expect(f.draft.attachments).toHaveLength(1)
  expect(f.saved).toEqual([])
})

test('only saved notes can follow a non-private planning task after navigation', () => {
  const owner = {
    id: 'task',
    project_id: 'project',
    incognito: false,
    archived_at: null,
    planning: { planFile: 'plans/plan.md', idea: 'Plan', finalizedAt: null },
  } as Parameters<typeof canStageWireframeFeedback>[0]
  expect(canStageWireframeFeedback(owner, owner, false, false)).toBe(true)
  expect(canStageWireframeFeedback(owner, owner, false, true)).toBe(false)
  const privateTask = { ...owner, incognito: true }
  expect(canStageWireframeFeedback(privateTask, privateTask, true, false)).toBe(true)
  expect(canStageWireframeFeedback(privateTask, privateTask, false, false)).toBe(false)
  for (const changed of [
    undefined,
    privateTask,
    { ...owner, id: 'new' },
    { ...owner, project_id: 'other' },
    { ...owner, archived_at: 123 },
    { ...owner, planning: null },
    { ...owner, planning: { ...owner.planning!, planFile: 'plans/other.md' } },
    { ...owner, planning: { ...owner.planning!, finalizedAt: 1 } },
  ]) {
    expect(canStageWireframeFeedback(owner, changed, true, false)).toBe(false)
    expect(canStageWireframeFeedback(owner, changed, false, false)).toBe(false)
  }
})

test('workspace feedback stays with the originating ordinary task', () => {
  const owner = { id: 'task', project_id: 'project', incognito: false, archived_at: null }
  expect(canStageWireframeFeedback(owner, owner, true, true)).toBe(true)
  expect(canStageWireframeFeedback(owner, owner, false, false)).toBe(true)
  expect(canStageWireframeFeedback(owner, { ...owner, project_id: 'other' }, true, false)).toBe(false)
})

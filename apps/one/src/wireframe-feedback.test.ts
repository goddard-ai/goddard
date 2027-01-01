import { test, expect } from 'bun:test'
import type { WakuClient, MessageAttachment } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { prepareComposerSubmission } from './composer-submission'
import type { InlinePaste } from './composer-inline-pastes'
import { canStageWireframeFeedback, stageWireframeFeedback } from './wireframe-feedback'

function fixture() {
  let current = true
  const target = { id: 'task', incognito: false }
  const draft = {
    text: 'Unsent message',
    attachments: [{ name: 'existing' }] as MessageAttachment[],
  }
  const slot = { draft, pastes: [] as InlinePaste[] }
  const uploads: string[] = []
  const saved: string[] = []
  const store = {
    drafts: { task: slot },
    edit(task: typeof target, value: string, pastes: InlinePaste[]) {
      expect(task).toEqual(target)
      draft.text = value
      slot.pastes = pastes
    },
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
    slot,
    uploads,
    saved,
    leave() {
      current = false
    },
    stage(text: string, active = true) {
      return stageWireframeFeedback(client, store, target, text, () => current, active)
    },
  }
}

test('wireframe feedback appends labeled chips without replacing the draft or submitting', async () => {
  const f = fixture()
  f.draft.text = 'Update the layout.'
  const note = 'Wireframe feedback: design.wireframe.html\n> Keep the sidebar visible.'
  await f.stage(note)
  await f.stage('  ' + note + '\n')
  expect(f.draft.text).toBe('Update the layout. ' + note)
  const submission = prepareComposerSubmission(f.draft.text, [], f.slot.pastes)
  expect(submission.text).toBe(f.draft.text)
  expect(submission.annotations?.atoms).toEqual([
    { label: 'Wireframe feedback (2 lines)', payload: note },
  ])
  const original = f.slot.pastes[0]!
  await f.stage('New note')
  expect(f.slot.pastes[0]).toEqual(original)
  expect(f.slot.pastes[1]!.revision).not.toBe(original.revision)
  expect(f.uploads).toEqual([])
  expect(f.draft.attachments.map(item => item.name)).toEqual(['existing'])
  expect(f.saved).toEqual(['task', 'task'])
})

test('feedback saves expanded text and keeps chip identity only in the resident editor', async () => {
  const task = { id: 'task', incognito: false }
  let draft = { text: 'Review this\n' }
  const client = {
    async request(command: { type: string; changes: { draft: typeof draft }[] }) {
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts')
        return { type: 'composerDrafts', drafts: { sessions: { task: draft } } }
      if (command.type !== 'applyComposerDraftChanges') throw new Error(command.type)
      draft = JSON.parse(JSON.stringify(command.changes[0]!.draft))
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  await stageWireframeFeedback(client, store, task, 'Note', () => true)
  await store.save(task)
  expect(draft).toEqual({ text: 'Review this\nNote' })
  const revision = store.drafts.task!.pastes![0]!.revision
  await store.load()
  expect(store.drafts.task!.pastes![0]!.revision).toBe(revision)
  const reopened = createComposerDraftStore(client)
  await reopened.load()
  expect(reopened.drafts.task!.draft).toEqual(draft)
  expect(reopened.drafts.task!.pastes).toBeUndefined()
})

test('saved feedback uses the original draft after navigation and keeps UTF-16 offsets', async () => {
  const f = fixture()
  f.draft.text = '📐'
  await f.stage('Note', false)
  expect(f.draft.text).toBe('📐\n\nNote')
  expect(f.slot.pastes[0]).toMatchObject({ start: 4, end: 8 })
  expect(f.saved).toEqual(['task'])
})

test('wireframe notes above 64 KiB use a deduplicated file attachment', async () => {
  const f = fixture()
  f.draft.text = ''
  const limit = 'é'.repeat(32768)
  await f.stage(limit)
  expect(f.draft.text).toBe(limit)
  expect(f.uploads).toEqual([])
  const large = 'x'.repeat(65537)
  await f.stage(large)
  await f.stage(large)
  expect(f.draft.attachments.map(item => item.name)).toEqual(['existing', 'wireframe-feedback.txt'])
  expect(f.slot.pastes).toHaveLength(1)
  expect(f.saved).toEqual(['task', 'task'])
})

test('leaving during the attachment upload never changes a different composer', async () => {
  const f = fixture()
  const note = 'N'.repeat(65537)
  const attachment = f.stage(note)
  f.leave()
  await expect(attachment).rejects.toThrow('task changed')
  await expect(f.stage('Other')).rejects.toThrow('task changed')
  expect(f.uploads).toEqual([note])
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

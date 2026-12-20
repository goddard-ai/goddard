import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { createComposerDraftStore } from './composer-draft-store'
import { composerDraftTarget } from './composer-drafts'
import type { InboxDetail } from './github-inbox-detail-data'
import {
  githubTaskPrompt,
  seedExistingGithubFixDraft,
  seedGithubFixDraft,
  seedGithubTaskDraft,
} from './github-task-draft'
import { newTask } from './new-task'

const item = {
  kind: 'pullRequest',
  projectId: 'project',
  cwd: '/repo',
  detail: { summary: { number: 42, title: 'Improve this', url: 'https://github.com/o/r/pull/42' } },
} as InboxDetail

test('GitHub task prompts match desktop wording for issues, pull requests, and failing checks', () => {
  expect(githubTaskPrompt(item, false)).toBe(
    'Work on pull request #42: Improve this\nhttps://github.com/o/r/pull/42',
  )
  expect(githubTaskPrompt(item, true)).toBe(
    'Fix the failing checks on pull request #42: Improve this\nhttps://github.com/o/r/pull/42',
  )
  expect(githubTaskPrompt({ ...item, kind: 'issue' } as InboxDetail, false)).toBe(
    'Work on issue #42: Improve this\nhttps://github.com/o/r/pull/42',
  )
})

test('seeding keeps an existing project draft and separates a private draft', async () => {
  const client = {
    request: async () => ({
      type: 'settings',
      settings: { composer_drafts_experiment_enabled: false },
    }),
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  const task = newTask('project')
  const target = composerDraftTarget(task, 'project')
  const attachments = [{ name: 'notes.txt' }] as Parameters<typeof store.setAttachments>[1]
  store.setAttachments(target, attachments)
  seedGithubTaskDraft(store, task, 'generated prompt')
  expect(store.drafts[target.id]?.draft.text).toBe('generated prompt')
  expect(store.drafts[target.id]?.draft.attachments).toEqual(attachments)
  store.edit(target, 'my existing draft')
  seedGithubTaskDraft(store, task, 'another prompt')
  expect(store.drafts[target.id]?.draft.text).toBe('my existing draft')
  const privateTask = { ...newTask('project'), incognito: true }
  seedGithubTaskDraft(store, privateTask, 'private prompt')
  expect(store.drafts[composerDraftTarget(privateTask, 'project').id]?.draft.text).toBe(
    'private prompt',
  )
  expect(store.drafts[target.id]?.draft.text).toBe('my existing draft')
})

test('seeding waits for draft loading rather than overwriting unknown saved content', () => {
  const store = createComposerDraftStore()
  expect(() => seedGithubTaskDraft(store, newTask('project'), 'prompt')).toThrow('still loading')
  expect(Object.keys(store.drafts)).toEqual([])
})

test('Fix prepends findings and preserves an existing draft as an addendum', async () => {
  const client = {
    request: async () => ({
      type: 'settings',
      settings: { composer_drafts_experiment_enabled: false },
    }),
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  const task = newTask('project')
  const target = composerDraftTarget(task, 'project')
  store.edit(target, 'my draft  \n')
  seedGithubFixDraft(store, task, 'findings')
  expect(store.drafts[target.id]?.draft.text).toBe('findings\n\nmy draft')
})

test('Fix on an existing task keeps its project new-task draft separate', async () => {
  const client = {
    request: async () => ({
      type: 'settings',
      settings: { composer_drafts_experiment_enabled: false },
    }),
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  const task = newTask('project')
  const projectTarget = composerDraftTarget(task, 'project')
  store.edit(projectTarget, 'project draft')
  store.edit(task, 'task draft')
  seedExistingGithubFixDraft(store, task, 'findings')
  expect(store.drafts[task.id]?.draft.text).toBe('findings\n\ntask draft')
  expect(store.drafts[projectTarget.id]?.draft.text).toBe('project draft')
})

test('a saved project draft is preserved and a new prompt is saved to its project', async () => {
  const calls: any[] = []
  const client = {
    request: async (command: any) => {
      calls.push(command)
      if (command.type === 'getSettings')
        return { type: 'settings', settings: { composer_drafts_experiment_enabled: true } }
      if (command.type === 'loadComposerDrafts')
        return {
          type: 'composerDrafts',
          drafts: { new_sessions: { project: { text: 'saved draft' } } },
        }
      return { type: 'ack' }
    },
  } as unknown as WakuClient
  const store = createComposerDraftStore(client)
  await store.load()
  seedGithubTaskDraft(store, newTask('project'), 'generated')
  expect(store.drafts['new:project']?.draft.text).toBe('saved draft')
  const other = newTask('other')
  seedGithubTaskDraft(store, other, 'generated')
  await store.save(composerDraftTarget(other, 'other'))
  const writes = calls.filter((call) => call.type === 'applyComposerDraftChanges')
  expect(writes).toHaveLength(1)
  expect(writes[0].changes).toEqual([
    { target: { type: 'newSession', projectId: 'other' }, draft: { text: 'generated' } },
  ])
})

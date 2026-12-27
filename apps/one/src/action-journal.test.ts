import { activateLocalDraft, newTask, prepareNewTask } from './new-task'
import { createDraftWorktree } from './draft-workspace'
import { saveModelSettings } from './model-settings'
import { afterEach, beforeEach, expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { actionJournal, createActionJournal, recordOperation } from './action-journal'
import { suggestions } from './suggestion-settings'
import { submittedPrompt, suggestedPrompts } from './suggested-prompts'
const session = crypto.randomUUID()
const source = { turn: crypto.randomUUID(), taskType: 'feature' }
const choice = (id: string) => ({
  type: 'choice' as const,
  choice: id,
  probabilities: { [id]: 0.4, commit: 0.3 },
})
beforeEach(() => {
  suggestions.state.enabled = true
})
afterEach(() => {
  suggestions.state.enabled = false
  suggestedPrompts.restore('test', {}, null)
})
test('restore only recognized action IDs, tolerate torn rows and keep 200 across restart', () => {
  const saved = JSON.stringify({ session, at: 10, action: 'sync', text: 'private' })
  const journal = createActionJournal(
    [saved, '{', saved.replace('sync', 'private'), saved.replace(session, 'bad')].join('\n'),
  )
  expect(journal.recent()).toEqual(['sync'])
  expect(journal.latest(session)?.at).toBe(10)
  expect(journal.serialize()).not.toContain('private')
  for (let i = 0; i < 199; i++) journal.record(null, 'push')
  journal.record(session, 'commit')
  const restored = createActionJournal(journal.serialize())
  expect(restored.recent()).toHaveLength(200)
  expect(restored.recent()).not.toContain('sync')
  expect(restored.latest(session)?.action).toBe('commit')
})
test('an adopted prediction resolves independently of other sessions, unlisted actions and missed prompts', () => {
  const log: object[] = []
  const journal = createActionJournal('', (file, row) => {
    if (file === 'action-predictions') log.push(row)
  })
  const id = journal.predict(session, choice('run-tests'), source)
  const other = journal.predict(session, choice('other'), source)
  const miss = journal.predict(session, choice('fix-ci'), { notification: 'thread' })
  const ticket = { pick: 'run-tests' }
  journal.attach(id, ticket)
  journal.adopt(id)
  journal.record(crypto.randomUUID(), 'new-prompt')
  journal.record(session, 'commit')
  expect(log).toHaveLength(3)
  expect(log[0]).toMatchObject({ id, ...source, candidates: ['commit', 'run-tests'] })
  journal.record(session, 'push')
  expect(log.at(-1)).toMatchObject({
    prediction: other,
    outcome: 'hit',
    action: 'push',
    adopted: false,
  })
  expect(ticket.pick).toBe('run-tests')
  journal.record(session, 'run-tests')
  expect(ticket.pick).toBeUndefined()
  expect(log.slice(-2)).toMatchObject([
    { prediction: id, outcome: 'hit', adopted: true },
    { prediction: miss, outcome: 'miss', adopted: false },
  ])
  journal.record(session, 'new-prompt')
  expect(log).toHaveLength(6)
})
test('PR discovery only fulfills open-pr, landing moots it, inbox ignore never resolves', () => {
  const log: object[] = []
  const journal = createActionJournal('', (file, row) => {
    if (file === 'action-predictions') log.push(row)
  })
  journal.predict(session, choice('ignore'), { notification: 'thread' })
  journal.predict(session, choice('open-pr'), source)
  journal.observeOpenPR(session)
  expect(log.at(-1)).toMatchObject({ action: 'open-pr', outcome: 'hit' })
  expect(journal.recent()).toEqual([])
  journal.predict(session, choice('open-pr'), source)
  journal.record(session, 'land')
  expect(log.at(-1)).toMatchObject({ action: 'land', outcome: 'miss' })
  journal.record(session, 'new-prompt')
  expect(log).toHaveLength(5)
})
test('private or disabled operations leave no traces, failed writes preserve memory', () => {
  const client = {} as WakuClient
  recordOperation(client, { id: session, incognito: true }, 'push')
  suggestions.state.enabled = false
  recordOperation(client, { id: session }, 'archive')
  expect(actionJournal(client).recent()).toEqual([])
  const journal = createActionJournal('', () => {
    throw Error('read only')
  })
  expect(journal.predict(session, choice('commit'), source)).toBeUndefined()
  suggestions.state.enabled = true
  journal.record(session, 'commit')
  expect(journal.recent()).toEqual(['commit'])
})
test('recognize typed templates without retaining the submitted text', () => {
  suggestedPrompts.state.overrides = { 'run-tests': { prompt: 'Run My Suite' } }
  expect(submittedPrompt('en', ' run MY suite ')).toBe('run-tests')
  expect(submittedPrompt('en', 'run my suite later')).toBeUndefined()
})

test('acknowledged task, worktree and model changes count once, retries and trait edits do not', async () => {
  const draft = newTask('project')
  const prepared = { ...prepareNewTask(draft, 'hello'), expectedProjectPath: '/repo' }
  let saved = false
  const client = {
    request: async ({ type }: { type: string }) => {
      if (type === 'loadTaskState')
        return {
          type: 'taskState',
          projects: [{ id: 'project', path: '/repo' }],
          sessions: saved ? [draft] : [],
        }
      if (type === 'workspace')
        return {
          type: 'workspace',
          result: { type: 'worktreeCreated', worktree: { path: '/tree', name: 'branch' } },
        }
      saved = true
      return { type: 'taskStateSaved', sessions: [draft] }
    },
  } as unknown as WakuClient
  await activateLocalDraft(
    client,
    prepared,
    false,
    () => {},
    () => {},
  )
  await activateLocalDraft(
    client,
    prepared,
    true,
    () => {},
    () => {},
  )
  await createDraftWorktree(client, { ...draft, workspace: { kind: 'newWorktree' } }, '/repo')
  await saveModelSettings(client, { ...draft, model: 'next' }, draft)
  await saveModelSettings(client, { ...draft, reasoning_effort: 'high' }, draft)
  expect(actionJournal(client).recent()).toEqual(['new-task', 'new-worktree', 'switch-model'])
})

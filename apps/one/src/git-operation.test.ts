import { expect, test } from 'bun:test'
import {
  beginGitOperation, commitStatus, gitOperationState, gitRecoveryWarning,
  pendingGitOperation, requireClearGitJournal, watchGitOperation,
} from './git-operation'

test('a reopened panel waits for the original checkout operation before reading recovery state', async () => {
  const finish = beginGitOperation('east/repo')!
  const reopened = pendingGitOperation('east/repo')
  expect(reopened).toBeDefined()
  expect(beginGitOperation('east/repo')).toBeNull()
  const other = beginGitOperation('west/repo')!
  expect(pendingGitOperation('west/repo')).not.toBe(reopened)
  finish()
  await reopened
  expect(pendingGitOperation('east/repo')).toBeUndefined()
  const next = beginGitOperation('east/repo')!
  finish()
  expect(beginGitOperation('east/repo')).toBeNull()
  next()
  other()
})

test('commit progress survives dialog dismissal and stays on its own checkout', async () => {
  const checkout = 'east/feature'
  const labels: Array<string | null> = []
  const stop = watchGitOperation(checkout, () => {
    const action = gitOperationState(checkout)?.action
    labels.push(action ? commitStatus[action] : null)
  })
  const generating = beginGitOperation(checkout, 'generate')!
  generating()
  const finish = beginGitOperation(checkout, 'both')!
  const pending = pendingGitOperation(checkout)
  expect(beginGitOperation(checkout, 'push')).toBeNull()
  generating()
  expect(gitOperationState(checkout)?.action).toBe('both')
  expect(gitOperationState('west/feature')).toBeUndefined()
  finish()
  await pending
  stop()
  expect(labels).toEqual(['commit.generating_message', null, 'commit.committing_and_pushing', null])
})

test('late Git failures distinguish remote tasks without disclosing private titles', () => {
  const task = { title: 'Release candidate' }
  expect(gitRecoveryWarning('push', null, true)).toStartWith('Remote terminal — ')
  expect(gitRecoveryWarning('commit', null, false)).toStartWith('Terminal — ')
  const rejected = gitRecoveryWarning('push', task, true)
  expect(rejected).toContain('Remote task “Release candidate”')
  expect(rejected).toContain('Check the remote before retrying')
  const conflict = gitRecoveryWarning('conflict', { ...task, incognito: true }, true)
  expect(conflict).not.toContain(task.title)
  expect(conflict).toContain('Open the Git panel')
  expect(gitRecoveryWarning('commit', task, false)).toContain('Check Git history')
})

test('fresh Git mutations require both checkout journals to be empty', () => {
  const values = new Map<string, string>()
  const storage = { getItem: (key: string) => values.get(key) ?? null }
  const check = () => requireClearGitJournal(storage, 'east')
  const sync = () => requireClearGitJournal(storage, 'east', 'sync')
  values.set('goddard.one.pending-commit:west', 'other')
  expect(check).not.toThrow()
  values.set('goddard.one.pending-sync:east', 'stopped')
  expect(check).toThrow('pending Git')
  // runGitSync compares its own exact receipt separately.
  expect(sync).not.toThrow()
  values.set('goddard.one.pending-commit:east', 'uncertain')
  expect(sync).toThrow('pending Git')
  values.delete('goddard.one.pending-sync:east')
  expect(check).toThrow('pending Git')
  expect(() => requireClearGitJournal({ getItem() { throw new Error('unavailable') } }, 'east'))
    .toThrow('unavailable')
})

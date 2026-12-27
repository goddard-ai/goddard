import { expect, test } from 'bun:test'
import { beginGitOperation, gitRecoveryWarning, pendingGitOperation } from './git-operation'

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

test('late Git failures distinguish remote tasks without disclosing private titles', () => {
  const task = { title: 'Release candidate' }
  const rejected = gitRecoveryWarning('push', task, true)
  expect(rejected).toContain('Remote task “Release candidate”')
  expect(rejected).toContain('Check the remote before retrying')
  const conflict = gitRecoveryWarning('conflict', { ...task, incognito: true }, true)
  expect(conflict).not.toContain(task.title)
  expect(conflict).toContain('Open the Git panel')
  expect(gitRecoveryWarning('commit', task, false)).toContain('Check Git history')
})

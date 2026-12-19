import { expect, test } from 'bun:test'
import { beginGitOperation, pendingGitOperation } from './git-operation'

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

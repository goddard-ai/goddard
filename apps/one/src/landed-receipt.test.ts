import { expect, test } from 'bun:test'
import type { CommitEntry } from '@waku/client'
import { landedReceipt } from './landed-receipt'

test('landed disclosure counts loaded commits separately from the daemon cap', () => {
  const commits = Array.from({ length: 8 }, (_, i) => ({ sha: String(i) }) as CommitEntry)
  const notice = { type: 'landed' as const, base: 'feature/%{count}', commits, ahead: 13 }
  const folded = landedReceipt('en', notice, false)
  expect(folded.title).toBe('Landed on feature/%{count}')
  expect(folded.commits).toEqual(commits.slice(0, 5))
  expect(folded.toggle).toBe('Show 3 more commits')
  expect(folded.remainder).toBeNull()
  const expanded = landedReceipt('zh-CN', notice, true)
  expect(expanded.commits).toEqual(commits)
  expect(expanded.toggle).toBe('收起提交列表')
  expect(expanded.remainder).toBe('仅显示前 8/13 个')
  const short = landedReceipt('en', { ...notice, commits: commits.slice(0, 5) }, false)
  expect(short.toggle).toBeNull()
  expect(short.remainder).toBe('…and 8 more')
})

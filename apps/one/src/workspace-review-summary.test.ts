import { hiddenDiffNote } from './diff-presentation'
import { desktopText } from './desktop-language'
import { expect, test } from 'bun:test'
import { reviewSourceLabel, reviewTotals } from './workspace-review-summary'

test('review totals count Git numstat columns, ignoring binary markers and malformed lines', () => {
  expect(reviewTotals('2\t4\tfile name.ts\n-\t-\timage.png\n3\t0\ta\tb\n1\t2\ninvalid')).toEqual({
    additions: 5,
    deletions: 4,
    files: 3,
  })
  expect(reviewTotals('')).toEqual({ files: 0, additions: 0, deletions: 0 })
  expect(reviewTotals('2\t0\t"new\\tfile"\n1\t1\ttracked', new Set(['new\tfile']))).toEqual({
    files: 1, additions: 2, deletions: 0,
  })
})
test('Last Turn means the exact checkpoint, not the same numbered turn in another task', () => {
  const source = { lastTurn: { session_id: 'task', turn_id: 'a', turn_count: 4 } }
  expect(reviewSourceLabel(source, { lastTurn: { ...source.lastTurn } })).toBe('Last Turn')
  for (const change of [{ session_id: 'other' }, { turn_id: 'b' }, { turn_count: 5 }]) {
    expect(reviewSourceLabel(source, { lastTurn: { ...source.lastTurn, ...change } })).toBe(
      'Turn 4',
    )
  }
  expect(reviewSourceLabel(source, null)).toBe('Turn 4')
  expect(reviewSourceLabel('staged', source)).toBe('Staged')
})

test('localized review labels distinguish the latest checkpoint from older turns', () => {
  const source = { lastTurn: { session_id: 'task', turn_id: 'a', turn_count: 4 } }
  expect(reviewSourceLabel(source, source, 'ja')).toBe('前回のターン')
  expect(reviewSourceLabel(source, null, 'ja')).toBe('ターン 4')
  expect(reviewSourceLabel('staged', source, 'ja')).toBe('ステージ済み')
  expect(reviewSourceLabel(source, source, 'zh-CN')).toBe('上一轮')
  expect(reviewSourceLabel(source, null, 'zh-CN')).toBe('第 4 轮')
  expect(reviewSourceLabel('branch', source, 'zh-CN')).toBe('分支')
})

test('review pagination and collapsed previews keep their counts across locales', () => {
  expect(hiddenDiffNote(0, 'ja')).toBeNull()
  expect(hiddenDiffNote(1, 'ja')).toBe('残り 1 行 · レビューを開くと変更全体を読めます')
  expect(hiddenDiffNote(24, 'zh-CN')).toBe('还有 24 行 · 打开审阅查看完整更改')
  expect(desktopText('zh-CN', 'diff.page_count', { page: 2, total: 7 })).toBe('第 2 页，共 7 页')
  expect(desktopText('en', 'transcript.changed_file', { count: 1 })).toBe('Changed 1 file')
  expect(desktopText('en', 'transcript.review_changes')).toBe('Review')
})

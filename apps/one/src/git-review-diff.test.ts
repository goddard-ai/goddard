import { expect, test } from 'bun:test'
import { parseGitReviewDiff } from './git-review-diff'

test('keeps every changed row and its line number beyond the transcript limit', async () => {
  const patch = `diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,2 +1,1002 @@\n context\n--- actual deleted text\n${Array.from({ length: 1001 }, (_, i) => `+line ${i}`).join('\n')}\n\\ No newline at end of file\n`
  const lines = await parseGitReviewDiff(patch, () => true)
  expect(lines?.length).toBe(1005)
  expect(lines?.[2]).toEqual({
    kind: 'remove',
    text: '-- actual deleted text',
    oldLine: 2,
    newLine: null,
  })
  expect(lines?.[1003]).toEqual({ kind: 'add', text: 'line 1000', oldLine: null, newLine: 1002 })
  expect(lines?.at(-1)?.text).toBe('\\ No newline at end of file')
})

test('cancels obsolete parsing and leaves unsupported diffs for raw display', async () => {
  const patch = `@@ -1 +1 @@\n${'+line\n'.repeat(2000)}`
  let active = true
  const pending = parseGitReviewDiff(patch, () => active)
  active = false
  expect(await pending).toBeNull()
  expect(await parseGitReviewDiff('Binary files a and b differ\n', () => true)).toEqual([])
  expect(await parseGitReviewDiff('@@ malformed\n+text\n', () => true)).toEqual([])
})

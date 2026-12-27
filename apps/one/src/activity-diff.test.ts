import { expect, test } from 'bun:test'
import { activityDiffRows } from './diff-presentation'
import { activityFileTarget, transcriptWorkspaceFile } from './file-finder-links'

test('activity only shows gaps for context the provider omitted', () => {
  const diff = [
    '@@ -10,9 +10,9 @@',
    ...Array(8).fill(' kept'),
    '-old',
    '+new',
    '@@ -21 +21 @@',
    '-a',
    '+b',
  ].join('\n')
  const { files, showHeaders, note } = activityDiffRows([{ path: 'one.rs', diff }])
  const rows = files[0]!.lines
  expect(showHeaders).toBe(false)
  expect(rows.filter((row) => row.kind === 'gap').map((row) => row.hiddenLines)).toEqual([9, 2])
  expect(rows.filter((row) => row.kind === 'context')).toHaveLength(8)
  expect(rows.find((row) => row.kind === 'remove')?.oldLine).toBe(18)
  expect(rows.at(-1)?.newLine).toBe(21)
  expect(note).toBeNull()
})

test('bare hunks have no leading label or invented positions and keep subsequent separators', () => {
  const { files } = activityDiffRows([{ path: 'one', diff: '@@\n-old\n+new\n@@\n+more\n' }])
  expect(files[0]!.lines.map((row) => [row.kind, row.text, row.newLine, row.oldLine])).toEqual([
    ['remove', 'old', null, null],
    ['add', 'new', null, null],
    ['hunk', '', null, null],
    ['add', 'more', null, null],
  ])
})

test('file headers share a single transcript limit with code and a single exact count', () => {
  const first = { path: 'one', diff: '@@\n' + '+line\n'.repeat(398) }
  const second = { path: 'two', diff: '@@\n+extra\n' }
  const result = activityDiffRows([first, second])
  expect(result.files.map((file) => file.lines.length)).toEqual([398, 0])
  expect(result.note).toBe('1 more line · open Review to read the whole change')
  const many = activityDiffRows(Array.from({ length: 220 }, () => second))
  expect(many.files.length).toBe(200)
  expect(many.note).toBe('40 more lines · open Review to read the whole change')
  const single = activityDiffRows([{ path: 'one', diff: '@@\n' + '+line\n'.repeat(420) }])
  expect(single.files[0]!.lines.length).toBe(400)
  expect(single.note).toBe('20 more lines · open Review to read the whole change')
})

test('activity file targets preserve literal workspace paths on local and remote hosts', () => {
  for (const root of ['/work/100% repo', 'C:\\work\\repo']) {
    const path = 'src/a #L7%20.ts:42'
    const target = activityFileTarget(root, path)!
    expect(transcriptWorkspaceFile(root, target)).toEqual({ path, position: undefined })
    expect(activityFileTarget(root, '../other')).toBeNull()
  }
  expect(activityFileTarget('/repo', '/outside/a')).toBe('/outside/a')
  expect(activityFileTarget('/repo', 'https://example.org')).toBe('/repo/https%3A/example.org')
  expect(activityFileTarget('/repo', 'a\0b')).toBeNull()
  expect(activityFileTarget('/repo', '/repo/lib.rs')).toBe('/repo/lib.rs')
})

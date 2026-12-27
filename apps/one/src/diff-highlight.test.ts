import { expect, test } from 'bun:test'
import { diffHighlighter } from './diff-highlight'
import { languages } from './diff-languages'
import { parseUnifiedDiff, type DiffLine } from './diff-presentation'
import { parseGitReviewDiff } from './git-review-diff'
import { prepareDiffFiles, preparePagedDiffFile } from './git-diff-stack'

function spans(line: DiffLine) {
  return line.tokens?.map(({ start, end, kind }) => [line.text.slice(start, end), kind]) ?? []
}

test('preserves Unicode offsets, comments, escapes and numeric suffixes', () => {
  const line: DiffLine = {
    kind: 'add',
    text: '😀 const Ångström = format("a\\"b", 1.2e-3f64) // test',
    oldLine: null,
    newLine: 1,
  }
  diffHighlighter('src/index.tsx')!(line)
  expect(spans(line)).toEqual([
    ['const', 'keyword'],
    ['Ångström', 'ty'],
    ['format', 'function'],
    ['"a\\"b"', 'string'],
    ['1.2e-3f64', 'number'],
    ['// test', 'comment'],
  ])
})

test('old and new multiline state advance independently across context and reset at hunks', async () => {
  const patch = [
    '@@ -1,3 +1,3 @@',
    '-/* old',
    '+const s = `new',
    ' both',
    '-end */ return 1',
    '+end`; /* open',
    '@@ -9 +9 @@',
    '-return 2',
    '+return 3',
  ].join('\n')
  const lines = (await parseGitReviewDiff(patch, () => true, 'example.ts'))!
  expect(spans(lines[3]!)).toEqual([['both', 'string']])
  expect(spans(lines[4]!)).toEqual([
    ['end */', 'comment'],
    ['return', 'keyword'],
    ['1', 'number'],
  ])
  expect(spans(lines[5]!)).toEqual([
    ['end`', 'string'],
    ['/* open', 'comment'],
  ])
  expect(spans(lines[8]!)).toEqual([
    ['return', 'keyword'],
    ['3', 'number'],
  ])
})

test('review highlights before collapsing unchanged lines in both normal and paged preparation', async () => {
  const patch = [
    'diff --git a/lib.rs b/lib.rs',
    '--- a/lib.rs',
    '+++ b/lib.rs',
    '@@ -1,11 +1,11 @@',
    ' /* open',
    ...Array(9).fill(' hidden'),
    '-old */',
    '+new */',
  ].join('\n')
  const file = { label: 'lib.rs', patch }
  const files = await prepareDiffFiles([file], true, () => true)
  const paged = await preparePagedDiffFile(file, true, () => true)
  for (const prepared of [files![0]!, paged!.file]) {
    expect(prepared.rows.some((row) => row.kind === 'gap')).toBe(true)
    expect(spans(prepared.lines.at(-1)!)).toEqual([['new */', 'comment']])
  }
})

test('language aliases compile and unknown paths and oversized rows remain plain', () => {
  for (const { tags } of languages) {
    for (const tag of tags.split(' ')) expect(diffHighlighter('test.' + tag)).toBeDefined()
  }
  expect(diffHighlighter('Dockerfile')).toBeDefined()
  expect(diffHighlighter('unknown.txt')).toBeUndefined()
  const highlight = diffHighlighter('app.py')!
  for (const text of ['True '.repeat(4000), 'True '.repeat(300)]) {
    const row: DiffLine = { kind: 'context', text, oldLine: 1, newLine: 1 }
    highlight(row)
    expect(row.tokens).toBeUndefined()
    expect(row.text).toBe(text)
  }
})

test('activity context hidden before a change still determines its syntax', () => {
  const patch = [
    '@@ -1,7 +1,7 @@',
    ' /* open',
    ...Array(5).fill(' same'),
    '-old */',
    '+new */',
    '@@ -30 +30 @@',
    '-return 0',
    '+return 1',
  ].join('\n')
  const { lines } = parseUnifiedDiff(patch, {
    syntaxPath: 'lib.ts',
    contextLines: 1,
    hidePositionedHunks: true,
  })
  expect(lines[0]?.kind).toBe('gap')
  expect(spans(lines.find((line) => line.text === 'new */')!)).toEqual([['new */', 'comment']])
  expect(spans(lines.at(-1)!)).toEqual([
    ['return', 'keyword'],
    ['1', 'number'],
  ])
})

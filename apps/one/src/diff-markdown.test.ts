import { expect, test } from 'bun:test'
import { diffHighlighter } from './diff-highlight'
import { parseUnifiedDiff, type DiffLine } from './diff-presentation'
import { parseGitReviewDiff } from './git-review-diff'

function spans(line: DiffLine) {
  return line.tokens?.map(({ start, end, kind }) => [line.text.slice(start, end), kind]) ?? []
}

function documentLines(...texts: string[]) {
  const highlight = diffHighlighter('README.MD')!
  return texts.map((text) => {
    const line: DiffLine = { kind: 'add', text, oldLine: null, newLine: 1 }
    highlight(line)
    return spans(line)
  })
}

test('Markdown source highlights containers and inline syntax without altering the text', () => {
  expect(
    documentLines(
      '> 12) [X] **ship** _it_ | `test`',
      '  # Heading',
      '---',
      '[note]: https://example.org',
      '![alt](img.png) <user@host>',
      'snake_case_name \\*literal\\* 2 * 3',
    ),
  ).toEqual([
    [
      ['>', 'meta'],
      ['12)', 'meta'],
      ['[X]', 'literal'],
      ['**ship**', 'literal'],
      ['_it_', 'literal'],
      ['|', 'meta'],
      ['`test`', 'string'],
    ],
    [['# Heading', 'keyword']],
    [['---', 'meta']],
    [
      ['[note]', 'function'],
      [': https://example.org', 'comment'],
    ],
    [
      ['![alt]', 'function'],
      ['(img.png)', 'comment'],
      ['<user@host>', 'function'],
    ],
    [],
  ])
})

test('inline code and links honor delimiter lengths, escapes and Unicode offsets', () => {
  expect(documentLines('😀 ``a`b`` [a\\]b](c\\)d) <tag>', '```inline```')).toEqual([
    [
      ['``a`b``', 'string'],
      ['[a\\]b]', 'function'],
      ['(c\\)d)', 'comment'],
    ],
    [['```inline```', 'string']],
  ])
})

test('fences honor language flags, multiline state, delimiter and minimum closing length', () => {
  expect(
    documentLines(
      '  ~~~~Rust,no_run  ',
      '/* open',
      '~~~',
      '```',
      'end */ let x = 3;',
      '~~~~ trailing',
      '~~~~~',
      '## done',
    ),
  ).toEqual([
    [
      ['~~~~', 'meta'],
      ['Rust,no_run', 'ty'],
    ],
    [['/* open', 'comment']],
    [['~~~', 'comment']],
    [['```', 'comment']],
    [
      ['end */', 'comment'],
      ['let', 'keyword'],
      ['3', 'number'],
    ],
    [],
    [['~~~~~', 'meta']],
    [['## done', 'keyword']],
  ])
  for (const tag of ['md', 'mdx', 'unknown', '']) {
    const lines = documentLines('```' + tag, '# plain', '```', '# heading')
    expect(lines[1]).toEqual([])
    expect(lines[3]).toEqual([['# heading', 'keyword']])
  }
})

test('old and new fences are independent, including context and hunk resets', async () => {
  const patch = [
    '@@ -1,3 +1,3 @@',
    '-```python',
    '+```ts',
    ' # comment',
    '-return True',
    '+return true',
    '@@ -10 +10 @@',
    '-# old',
    '+# new',
  ].join('\n')
  const lines = (await parseGitReviewDiff(patch, () => true, 'doc.mdx'))!
  expect(spans(lines[3]!)).toEqual([])
  expect(spans(lines[4]!)).toEqual([
    ['return', 'keyword'],
    ['True', 'literal'],
  ])
  expect(spans(lines[5]!)).toEqual([
    ['return', 'keyword'],
    ['true', 'literal'],
  ])
  expect(spans(lines[8]!)).toEqual([['# new', 'keyword']])
})

test('hidden activity context preserves embedded state through a collapsed gap', () => {
  const patch = [
    '@@ -1,8 +1,8 @@',
    ' ```js',
    ' /* start',
    ...Array(5).fill(' hidden'),
    '-old */',
    '+new */',
  ].join('\n')
  const { lines } = parseUnifiedDiff(patch, {
    syntaxPath: 'doc.mdown',
    contextLines: 1,
    hidePositionedHunks: true,
  })
  expect(lines[0]?.kind).toBe('gap')
  expect(spans(lines.at(-1)!)).toEqual([['new */', 'comment']])
})

test('malformed Markdown leaves later valid syntax available', () => {
  const prefix = '<'.repeat(6000) + ' > ' + '['.repeat(6000)
  expect(documentLines(prefix + ' <plain text <user@host> **ok**')).toEqual([
    [
      ['<user@host>', 'function'],
      ['**ok**', 'literal'],
    ],
  ])
})

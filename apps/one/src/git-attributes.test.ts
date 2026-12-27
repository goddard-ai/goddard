import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { reviewLanguages } from './git-attributes'
import { workspaceReviewFiles } from './workspace-review-data'
import { prepareDiffFiles, preparePagedDiffFile } from './git-diff-stack'

const active = () => true
function fixture(contents: Record<string, string>) {
  const reads: { root: string; relative_path: string }[] = []
  const client = {
    async request({
      operation,
    }: {
      operation: { type: string; root: string; relative_path: string }
    }) {
      reads.push(operation)
      const content = contents[operation.relative_path]
      if (content === undefined) throw new Error('not found')
      if (operation.relative_path === '.gitattributes') await Bun.sleep(0)
      return { type: 'workspace', result: { type: 'textFile', content } }
    },
  } as unknown as WakuClient
  return { client, reads }
}

test('directory precedence is independent of reply order and attributes are read once per checkout directory', async () => {
  const { client, reads } = fixture({
    '.gitattributes':
      '*.x linguist-language=Rust\nsrc/** linguist-language=Python\n/exact.x linguist-language=Go',
    'src/.gitattributes':
      '*.x linguist-language=C linguist-language=Java\n/deep/a.x -linguist-language\nclear.x linguist-language',
    'src/deep/.gitattributes': 'b.x LINGUIST-LANGUAGE=Objective-C++',
  })
  const paths = [
    'exact.x',
    'src/exact.x',
    'src/deep/a.x',
    'src/deep/b.x',
    'src/clear.x',
    'other/exact.x',
  ]
  const tags = await reviewLanguages(client, '/remote/worktree', paths, active)
  expect(paths.map((p) => tags.get(p))).toEqual(['go', 'java', undefined, 'cpp', undefined, 'rust'])
  expect(reads.map((r) => r.relative_path).sort()).toEqual([
    '.gitattributes',
    'other/.gitattributes',
    'src/.gitattributes',
    'src/deep/.gitattributes',
  ])
  expect(reads.every((r) => r.root === '/remote/worktree')).toBe(true)
})

test('patterns handle globstars, ranges, negation, escaped spaces, Unicode and directory-only entries', async () => {
  const { client } = fixture({
    '.gitattributes': [
      '# ignored',
      'gen/**/file[0-9]?.src linguist-language=Go',
      'docs/[!a-c]*.txt linguist-language=Markdown',
      'a\\ b.x linguist-language=Objective-C',
      '\\#file linguist-language=Shell',
      'docs/ linguist-language=Ruby',
      'raw[.x linguist-language=Lua',
    ].join('\n'),
  })
  const paths = [
    'gen/file7😀.src',
    'gen/a/b/file9f.src',
    'gen/fileff.src',
    'docs/d.txt',
    'docs/b.txt',
    'nested/docs/d.txt',
    'a b.x',
    '#file',
    'raw[.x',
  ]
  const tags = await reviewLanguages(client, '/repo', paths, active)
  expect(paths.map((p) => tags.get(p))).toEqual([
    'go',
    'go',
    undefined,
    'markdown',
    undefined,
    undefined,
    'objc',
    'shell',
    'lua',
  ])
})

test('unknown declarations suppress suffix detection and paged review retains the override', async () => {
  const { client } = fixture({
    '.gitattributes': '*.ts linguist-language=Unknown\n*.data linguist-language=Rust',
  })
  const patch = ['test.ts', 'sample.data', 'main.rs']
    .map((name) => 'diff --git a/' + name + ' b/' + name + '\n@@ -0,0 +1 @@\n+let x = 1;\n')
    .join('')
  const files = (await workspaceReviewFiles(client, '/repo', patch, active))!
  const prepared = (await prepareDiffFiles(files, true, active))!
  expect(prepared[0]!.lines[1]!.tokens).toBeUndefined()
  expect(prepared[1]!.lines[1]!.tokens?.[0]?.kind).toBe('keyword')
  expect(prepared[2]!.lines[1]!.tokens?.[0]?.kind).toBe('keyword')
  const page = await preparePagedDiffFile(files[1]!, true, active)
  expect(page!.file.lines[1]!.tokens).toEqual(prepared[1]!.lines[1]!.tokens)
  expect(files.map((file) => file.patch).join('')).toBe(patch)
})

test('ignores unsafe patch paths and stops scheduling optional reads on cancellation', async () => {
  const { client, reads } = fixture({ '.gitattributes': '* linguist-language=Go' })
  await reviewLanguages(
    client,
    '/repo',
    ['../bad', 'safe/../../bad', '/abs/path', 'C:/file', 'bad\\path/a'],
    active,
  )
  expect(reads).toHaveLength(0)
  let current = true
  const pending = reviewLanguages(
    client,
    '/repo',
    Array.from({ length: 20 }, (_, i) => i + '/file'),
    () => current,
  )
  current = false
  expect((await pending).size).toBe(0)
  expect(reads.length).toBeLessThanOrEqual(4)
})

test('an unchanged patch picks up changed declarations without leaking across time or worktrees', async () => {
  const patch = 'diff --git a/a.ts b/a.ts\n@@ -0,0 +1 @@\n+const a = 1;\n'
  const contents: Record<string, string> = { '.gitattributes': '*.ts linguist-language=Python' }
  const { client } = fixture(contents)
  const first = await workspaceReviewFiles(client, '/a', patch, active)
  contents['.gitattributes'] = '*.ts linguist-language=Rust'
  const refreshed = await workspaceReviewFiles(client, '/a', patch, active)
  const other = await workspaceReviewFiles(fixture({}).client, '/b', patch, active)
  expect([first, refreshed, other].map((files) => files?.[0]?.language)).toEqual([
    'python',
    'rust',
    undefined,
  ])
  expect(other?.[0]?.patch).toBe(patch)
})

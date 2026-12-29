import { expect, test } from 'bun:test'
import { transcriptFileLink } from './transcript-file-link'

test('transcript file links carry file positions and use a new selection for each click', () => {
  for (const local of [true, false]) {
    const open = () => transcriptFileLink('/repo', 'file:///repo/src/my%20file.ts#L9C2', local)
    const first = open()
    const second = open()
    expect(first).toMatchObject({
      kind: 'file',
      standalone: false,
      target: {
        source: 'worktree',
        root: '/repo',
        path: 'src/my file.ts',
        position: { line: 9, column: 2 },
      },
    })
    if (first.kind !== 'file' || second.kind !== 'file') throw new Error('Missing file')
    expect(first.target.position?.id).not.toBe(second.target.position?.id)
    expect(transcriptFileLink('/repo', '/repo/docs.md#hello%20world', local)).toMatchObject({
      kind: 'file',
      target: { position: { heading: 'hello world' } },
    })
  }
})

test('a remote transcript cannot send a host file to the desktop file viewer', () => {
  for (const path of [
    '/other/readme.md',
    'file:///other/file.ts',
    'file://other/repo/a',
    'C:\\Users\\test\\file.txt',
    '\\\\server\\share\\notes.txt',
    '/repo/../other/src.ts',
  ]) {
    expect(transcriptFileLink('/repo', path, false)).toEqual({ kind: 'blocked' })
  }
  expect(transcriptFileLink('/repo', '/other/a.ts:10', false, true)).toMatchObject({
    kind: 'file',
    standalone: true,
    target: { root: '/other', path: 'a.ts', position: { line: 10, column: 1 } },
  })
  expect(transcriptFileLink('C:\\repo', 'C:\\repo\\a.ts:10', false)).toMatchObject({
    kind: 'file',
    standalone: false,
    target: { path: 'a.ts' },
  })
})

test('local links keep standalone Markdown, Finder reveal and web destinations distinct', () => {
  expect(transcriptFileLink('/repo', '/other/readme.md#summary', true)).toMatchObject({
    kind: 'file',
    standalone: true,
    target: { root: '/other', path: 'readme.md', position: { heading: 'summary' } },
  })
  expect(transcriptFileLink('/repo', '/other/a.ts:3', true)).toEqual({
    kind: 'reveal',
    path: '/other/a.ts',
  })
  expect(transcriptFileLink('/repo', 'https://example.com/repo/a.md', false)).toEqual({
    kind: 'external',
  })
})

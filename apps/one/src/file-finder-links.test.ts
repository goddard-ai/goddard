import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import { transcriptFilePath, transcriptFinderLinks, transcriptLocalMarkdownFile, transcriptWorkspaceFile } from './file-finder-links'

test('collects only visible in-workspace transcript links and file activities', async () => {
  const task = {
    messages: [
      {
        role: 'user',
        content:
          'Open @src/draft.ts and @src/**split**.ts and @src/`excluded`.ts and [absolute](/repo/notes%20one.md#L9).\n`@code.ts` [external](https://example.com/a) ![image](/repo/img.png)\n\n```\n@fenced.ts\n```\n\n<boss-session-rotation>@secret.txt</boss-session-rotation>',
      },
      {
        role: 'assistant',
        content:
          '[reference][doc] @../outside.txt @/elsewhere/file\n\n[doc]: /repo/src/other.ts:4:2',
      },
      { role: 'user', content: '@hidden.txt', hidden: true },
    ],
    transcript_blocks: [
      {
        content: {
          kind: 'activities',
          data: [
            { kind: 'fileRead', display_target: 'src/read.ts' },
            { kind: 'fileChange', file_changes: [{ path: '/repo/src/change.ts' }] },
            { kind: 'fileChange', file_changes: [{ path: 'one' }, { path: 'two' }] },
            { kind: 'command', display_target: 'not-a-file' },
          ],
        },
      },
    ],
  } as unknown as AgentSession
  expect(await transcriptFinderLinks(task, '/repo', () => true)).toEqual([
    'notes one.md',
    'src/change.ts',
    'src/draft.ts',
    'src/other.ts',
    'src/read.ts',
    'src/split.ts',
  ])
})

test('normalizes Windows roots and rejects obsolete scans', async () => {
  const task = {
    messages: [
      {
        role: 'assistant',
        content: '@src\\one.ts @..\\outside.ts [file](file:///C:/repo/src/two.ts#L3)',
      },
    ],
    transcript_blocks: [],
  } as unknown as AgentSession
  expect(await transcriptFinderLinks(task, 'C:\\repo', () => true)).toEqual([
    'src/one.ts',
    'src/two.ts',
  ])
  expect(await transcriptFinderLinks(task, 'C:\\repo', () => false)).toBeNull()
})

test('resolves transcript file links to their workspace and caret position', () => {
  expect(transcriptWorkspaceFile('/repo', 'file:///repo/notes%20one.md#L9C3')).toEqual({
    path: 'notes one.md',
    position: { line: 9, column: 3 },
  })
  expect(transcriptWorkspaceFile('/repo', '/repo/src/app.ts:4:2')).toEqual({
    path: 'src/app.ts',
    position: { line: 4, column: 2 },
  })
  expect(transcriptWorkspaceFile('/repo', '/repo/src/app.ts')).toEqual({
    path: 'src/app.ts',
    position: undefined,
  })
  expect(transcriptWorkspaceFile('/repo', '/repo/../other/app.ts')).toBeNull()
  expect(transcriptWorkspaceFile('/repo', 'https://example.com/repo/src/app.ts')).toBeNull()
})

test('preserves a Markdown link heading as its destination', () => {
  expect(transcriptWorkspaceFile('/repo', '/repo/guide.markdown#Caf%C3%A9-tea')).toEqual({
    path: 'guide.markdown',
    position: { heading: 'Café-tea' },
  })
})

test('decodes paths for file-manager reveal without passing caret suffixes or invalid paths', () => {
  expect(transcriptFilePath('file:///tmp/a%20b.txt#L4C2')).toBe('/tmp/a b.txt')
  expect(transcriptFilePath('/tmp/a.txt:4:2')).toBe('/tmp/a.txt')
  expect(transcriptFilePath('file:///tmp/a%00b.txt')).toBeNull()
  expect(transcriptFilePath('/tmp/a%00b.txt')).toBeNull()
  expect(transcriptFilePath('file://other-host/tmp/a.txt')).toBeNull()
})

test('opens standalone Markdown with its containing directory as the root', () => {
  expect(transcriptLocalMarkdownFile('file:///docs/Read%20me.md#Install')).toEqual({
    root: '/docs',
    path: 'Read me.md',
    position: { heading: 'Install' },
  })
  expect(transcriptLocalMarkdownFile('/README.md#L8')).toEqual({
    root: '/',
    path: 'README.md',
    position: { line: 8, column: 1 },
  })
  expect(transcriptLocalMarkdownFile('file://server/docs/guide.md')).toBeNull()
  expect(transcriptLocalMarkdownFile('/docs/image.png')).toBeNull()
})

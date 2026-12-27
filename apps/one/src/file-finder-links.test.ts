import { expect, test } from 'bun:test'
import type { AgentSession, TranscriptWindow, WakuClient } from '@waku/client'
import { activityDetailPath, earlierTranscriptReference, markdownPreviewWorkspaceFile, resolveTranscriptReference, transcriptReferencePath, transcriptFilePath, transcriptFinderLinks, transcriptStandaloneFile, transcriptWorkspaceFile } from './file-finder-links'

test('Markdown preview links resolve relative to the displayed file inside its workspace', () => {
  const resolve = (link: string) => markdownPreviewWorkspaceFile('/repo', 'docs/guide.md', link)
  expect(resolve('../src/main.ts#L8C4')).toEqual({
    path: 'src/main.ts', position: { line: 8, column: 4 },
  })
  expect(resolve('#a-heading')).toEqual({ path: 'docs/guide.md', position: { heading: 'a-heading' } })
  expect(resolve('other%20file.md')).toEqual({ path: 'docs/other file.md', position: undefined })
  expect(markdownPreviewWorkspaceFile('C:\\repo', 'docs\\guide.md', '../README.md')?.path)
    .toBe('README.md')
  for (const link of ['../%2e%2e/outside.md', '/outside.md', '//other/docs.md',
    'file://other/repo/docs.md', 'https://example.com/', 'javascript:alert(1)']) {
    expect(resolve(link)).toBeNull()
  }
})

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
  expect(transcriptStandaloneFile('file:///docs/Read%20me.md#Install')).toEqual({
    root: '/docs',
    path: 'Read me.md',
    position: { heading: 'Install' },
  })
  expect(transcriptStandaloneFile('/README.md#L8')).toEqual({
    root: '/',
    path: 'README.md',
    position: { line: 8, column: 1 },
  })
  expect(transcriptStandaloneFile('file://server/docs/guide.md')).toBeNull()
  expect(transcriptStandaloneFile('/docs/image.png')).toBeNull()
})

test('resolves a turn-relative reference on the daemon and preserves its heading', async () => {
  const requests: unknown[] = []
  const client = {
    request: async (request: unknown) => {
      requests.push(request)
      return { type: 'workspace', result: { type: 'referenceWorkspace', path: '/earlier/notes #2.md' } }
    },
  } as unknown as WakuClient
  const target = 'notes%20%232.md#setup'
  const context = { projectRoot: '/project', worktree: '/earlier' }
  const path = transcriptReferencePath(target)!
  expect(path).toBe('notes #2.md')
  const resolved = await resolveTranscriptReference(client, context, target, path)
  expect(requests).toEqual([{
    type: 'workspace',
    operation: { type: 'resolveReferenceFile', context, path },
  }])
  expect(transcriptStandaloneFile(resolved, false)).toEqual({
    root: '/earlier',
    path: 'notes #2.md',
    position: { heading: 'setup' },
  })
  expect(transcriptReferencePath('goddard://task/id')).toBeNull()
  expect(transcriptReferencePath('https://example.com/file')).toBeNull()
})

test('reads earlier bounded pages for the original prompt without crossing into another turn', async () => {
  const context = { projectRoot: '/project', worktree: '/earlier' }
  const first = {
    sessionId: 'task', revision: 4, entries: [{ seq: 10, turnId: 'turn' }],
    previous: { seq: 10, entryId: 'ten' }, hasMoreBefore: true,
  } as TranscriptWindow
  const pages = [
    { entries: [{ seq: 9, turnId: 'turn', data: { kind: 'activity' } }], previous: { seq: 9 }, hasMoreBefore: true },
    { entries: [
      { seq: 7, turnId: 'previous-turn' },
      { seq: 8, turnId: 'turn', data: { kind: 'message', message: { role: 'user', reference_context: context } } },
    ], previous: { seq: 7 }, hasMoreBefore: true },
  ]
  let reads = 0
  const client = {
    request: async () => ({
      type: 'transcriptWindow',
      window: { sessionId: 'task', revision: 4, ...pages[reads++] },
    }),
  } as unknown as WakuClient
  expect(await earlierTranscriptReference(client, first, 'turn', () => true)).toEqual(context)
  expect(reads).toBe(2)
  expect(first.entries).toHaveLength(1)
  expect(await earlierTranscriptReference(client, first, 'turn', () => false)).toBeUndefined()
  expect(reads).toBe(2)
})

test('activity detail links keep literal paths and name only one workspace target', () => {
  expect(activityDetailPath('/repo', { kind: 'fileRead', display_target: ' /repo/a b#L7 ' }))
    .toBe('a b#L7')
  expect(activityDetailPath('/repo', { kind: 'fileList', display_target: './src/lib' }))
    .toBe('src/lib')
  expect(activityDetailPath('/repo', { kind: 'fileChange', file_changes: [{ path: 'src/a%20.ts' }] }))
    .toBe('src/a%20.ts')
  expect(activityDetailPath('/repo', {
    kind: 'fileChange', file_changes: [{ path: 'one' }, { path: 'two' }],
  })).toBeNull()
  expect(activityDetailPath('/repo', { kind: 'command', display_target: 'build' })).toBeNull()
})

test('activity details never resolve against another checkout', () => {
  for (const path of ['../elsewhere', '/repo-other/file', 'a/../../escape', 'a\0b', '  ']) {
    expect(activityDetailPath('/repo', { kind: 'fileRead', display_target: path })).toBeNull()
  }
  expect(activityDetailPath(null, { kind: 'fileList', display_target: 'files' })).toBeNull()
  expect(activityDetailPath('C:\\repo', {
    kind: 'fileChange', file_changes: [{ path: 'C:\\repo\\src\\main.ts' }],
  })).toBe('src/main.ts')
})

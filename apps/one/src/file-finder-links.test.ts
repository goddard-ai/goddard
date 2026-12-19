import { expect, test } from 'bun:test'
import type { AgentSession } from '@waku/client'
import { transcriptFinderLinks } from './file-finder-links'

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

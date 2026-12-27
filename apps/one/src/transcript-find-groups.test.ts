import { expect, test } from 'bun:test'
import type { TranscriptWindow } from '@waku/client'
import {
  findWindowMessages,
  transcriptFindStatus,
  transcriptGroups,
} from './transcript-find-groups'

const window = {
  sessionId: 'task',
  entries: [
    { seq: 5, data: { kind: 'message', message: { id: 'visible', content: 'hit hit' } } },
    {
      seq: 6,
      data: {
        kind: 'message',
        message: { id: 'display', content: 'raw', display_content: 'é hit' },
      },
    },
    { seq: 7, data: { kind: 'message', message: { id: 'hidden', content: 'hit', hidden: true } } },
  ],
} as unknown as TranscriptWindow

const content = (entryId: string, offset = 0) => ({
  entryId,
  offset,
  field: 'content' as const,
  len: 3,
})
const output = { ...content('tool'), field: 'output' as const }

test('loaded messages use rendered fields and cycle independently of retained history', async () => {
  const loaded = await findWindowMessages(window, 'hit', () => true)
  const saved = [content('older'), content('visible'), content('visible', 4), output]
  const { matches, totals } = transcriptGroups(loaded, saved, false, null, true)
  expect(matches.map((m) => [m.entryId, m.field, m.offset])).toEqual([
    ['visible', 'content', 0],
    ['visible', 'content', 4],
    ['display', 'displayContent', 3],
  ])
  expect(transcriptFindStatus('en', 'hit', false, 1, totals)).toBe('2 of 3 +4+')
  expect(transcriptFindStatus('ja', 'hit', false, 1, totals)).toBe('3 +4+ 件中 2 件目')
  const local = transcriptGroups(loaded, saved.slice(1, 3), true, null, true)
  expect(transcriptFindStatus('zh-CN', 'hit', false, 0, local.totals)).toBe('1 / 3')
})

test('retained navigation preserves lazy outputs and unloaded suffixes but excludes hidden or replaced bodies', async () => {
  const loaded = await findWindowMessages(window, 'raw', () => true)
  const saved = [content('hidden'), content('display'), content('visible', 7), output]
  const { matches, totals } = transcriptGroups(loaded, saved, true, null, true)
  expect(matches).toEqual([saved[2], output])
  expect(transcriptFindStatus('en', 'raw', false, 1, totals)).toBe('0 of 0 +4')
  expect(transcriptFindStatus('en', '', false, 0, totals)).toBe('')
})

test('legacy searches retain their combined count and live changes remove obsolete text', async () => {
  const legacy = transcriptGroups(null, [content('old'), output], true, null, false)
  expect(transcriptFindStatus('en', 'hit', false, 1, legacy.totals)).toBe('2 of 2')
  const loaded = await findWindowMessages(window, 'hit', () => true)
  const live = {
    matches: [],
    complete: true,
    coverage: [
      { entryId: 'visible', field: 'content' as const, bytes: 0, complete: true },
      { entryId: 'display', field: 'content' as const, bytes: 0, complete: true },
    ],
  }
  const { matches, totals } = transcriptGroups(loaded, [], true, live, true)
  expect(matches).toEqual([])
  expect(transcriptFindStatus('en', 'hit', true, 0, totals)).toBe('Searching…')
  expect(transcriptFindStatus('en', 'hit', false, 0, totals)).toBe('No results')
})

test('a live reply updates the loaded count while a live tool output remains retained', async () => {
  const loaded = await findWindowMessages(window, 'stream', () => true)
  const tool = { ...output, live: { rowKey: 'block-0', activityId: 'tool' } }
  const reply = { ...content('reply'), live: { rowKey: 'message-reply' } }
  const live = { matches: [tool, reply], complete: true, coverage: [] }
  const mixed = transcriptGroups(loaded, [output], true, live, true)
  expect(mixed.matches).toEqual([reply])
  expect(transcriptFindStatus('en', 'stream', false, 0, mixed.totals)).toBe('1 of 1 +1')
  const toolOnly = transcriptGroups(loaded, [output], true, { ...live, matches: [tool] }, true)
  expect(toolOnly.matches).toEqual([tool])
})

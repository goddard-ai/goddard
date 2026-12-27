import { expect, test } from 'bun:test'
import { outputFind, outputFindRanges } from './transcript-output-find'

test('command search selects the right UTF-8 occurrence after trimming the disclosure', () => {
  const match = { entryId: 'cmd', field: 'output' } as const
  const find = outputFind(
    'foo',
    [
      { ...match, entryId: 'another', offset: 0 },
      { ...match, offset: 8 },
      { ...match, offset: 12 },
      { ...match, field: 'content', offset: 15 },
    ],
    2,
  )!
  expect(find.offsets).toEqual([8, 12])
  expect(outputFindRanges('  😀éFOO foo\n', find)).toEqual([
    { start: 3, end: 6, active: false },
    { start: 7, end: 10, active: true },
  ])
  expect(outputFindRanges('  😀éFOO bar\n', find)).toEqual([{ start: 3, end: 6, active: false }])
  expect(outputFindRanges('😀', { ...find, query: '😀', offsets: [1, 4] })).toEqual([])
  expect(outputFindRanges('  foo ', { ...find, query: 'foo ', offsets: [2] })).toEqual([])
})

test('large output keeps a bounded highlight window around the selected occurrence', () => {
  const matches = Array.from({ length: 20_000 }, (_, offset) => ({
    entryId: 'tool', field: 'output' as const, offset,
  }))
  for (const index of [0, 11_000, 19_999]) {
    const find = outputFind('x', matches, index)!
    expect(find.offsets).toHaveLength(500)
    expect(find.offsets).toContain(index)
    expect(find.active).toBe(index)
  }
})

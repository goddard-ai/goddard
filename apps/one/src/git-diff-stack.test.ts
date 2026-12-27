import { measuredViewportTop } from './list-viewport'
import { expect, test } from 'bun:test'
import {
  expandDiffFile,
  diffFilePage,
  REVIEW_LINE_LIMIT,
  diffStack,
  prepareDiffFiles,
  preparePagedDiffFile,
  stickyFile,
} from './git-diff-stack'

test('workspace headers pin after scrolling and slide away as the next file arrives', async () => {
  const files = await prepareDiffFiles(
    ['a', 'b'].map((label) => ({ label, patch: 'Binary files differ' })),
    true,
    () => true,
  )
  const stack = diffStack(files!)
  const frames = new Map(stack.items.map((item, index) => [
    item.key, { y: [0, 36, 100, 136][index]!, height: item.row === 'header' ? 36 : 64 },
  ]))
  expect(stack.headers).toEqual([0, 2])
  function sticky(previous: number, y: number) {
    const top = measuredViewportTop(stack.items, frames, { first: 0, end: 4 }, y, previous)
    expect(top).toBeDefined()
    return stickyFile(stack, frames, top!, y)
  }
  expect(sticky(0, 0)).toBeNull()
  expect(sticky(0, 1)).toEqual({ index: 0, offset: 0 })
  expect(sticky(0, 64)).toEqual({ index: 0, offset: 0 })
  expect(sticky(1, 80)).toEqual({ index: 0, offset: -16 })
  expect(sticky(0, 100)).toBeNull()
  expect(sticky(2, 120)).toEqual({ index: 1, offset: 0 })
  expect(sticky(3, 156)).toEqual({ index: 1, offset: 0 })
  expect(sticky(2, 55)).toEqual({ index: 0, offset: 0 })
  frames.set(stack.items[2]!.key, { y: 100, height: 40 })
  expect(sticky(0, 80)).toEqual({ index: 0, offset: -20 })
  frames.delete(stack.items[1]!.key)
  expect(measuredViewportTop(stack.items, frames, { first: 0, end: 4 }, 80)).toBeUndefined()
})

test('large selected files retain every diff row across bounded pages', async () => {
  const patch = '@@ -0,0 +1,50001 @@\n' + '+line\n'.repeat(REVIEW_LINE_LIMIT + 1)
  const prepared = (await preparePagedDiffFile({ label: 'big', patch }, true, () => true))!
  expect(prepared.pages).toBe(2)
  const first = diffFilePage(prepared, 0)
  const second = diffFilePage(prepared, 1)
  expect(first.rows).toHaveLength(REVIEW_LINE_LIMIT - 1)
  expect(second.rows).toHaveLength(2)
  expect([...first.rows, ...second.rows]).toEqual(prepared.file.rows)
  expect(diffStack([first]).items).toHaveLength(REVIEW_LINE_LIMIT)
  expect(diffFilePage(prepared, 99).rows).toEqual(second.rows)
  expect(await preparePagedDiffFile({ label: 'big', patch }, true, () => false)).toBeNull()
})

test('unparsed file content is also available across pages', async () => {
  const patch = Array.from({ length: REVIEW_LINE_LIMIT + 2 }, (_, i) => `raw ${i}`).join('\n')
  const prepared = (await preparePagedDiffFile({ label: 'raw', patch }, true, () => true))!
  expect(prepared.pages).toBe(2)
  const first = diffFilePage(prepared, 0)
  const second = diffFilePage(prepared, 1)
  expect([...(first.rawLines ?? []), ...(second.rawLines ?? [])]).toEqual(patch.split('\n'))
  expect(second.rawLines?.at(-1)).toBe(`raw ${REVIEW_LINE_LIMIT + 1}`)
})
test('workspace review keeps the complete ordered patch and cancels stale preparations', async () => {
  const files = ['a', 'b', 'c'].map((label) => ({
    label,
    patch: 'diff --git a/' + label + ' b/' + label + '\n@@ -1 +1 @@\n-old\n+new\n',
  }))
  const prepared = await prepareDiffFiles(files, true, () => true)
  const stack = diffStack(prepared!)
  expect(stack.headers.map((i) => prepared![stack.items[i]!.index]!.label)).toEqual(['a', 'b', 'c'])
  expect(prepared!.map((file) => file.patch)).toEqual(files.map((file) => file.patch))
  let active = true
  const pending = prepareDiffFiles(files, true, () => active)
  active = false
  expect(await pending).toBeNull()
})

test('exact limit includes the file header, and excess files remain available for verification', async () => {
  const patch = '@@ -0,0 +1,49999 @@\n' + '+line\n'.repeat(REVIEW_LINE_LIMIT - 1)
  const file = { label: 'big', patch }
  const exact = (await prepareDiffFiles([file], true, () => true))!
  expect(diffStack(exact).items).toHaveLength(REVIEW_LINE_LIMIT)
  expect(exact[0]!.truncated).toBeFalse()
  const longer = { label: 'big', patch: patch + '+last\n' }
  const next = { label: 'later', patch: 'still present' }
  const over = (await prepareDiffFiles([longer, next], true, () => true))!
  expect(over[0]!.truncated).toBeTrue()
  expect(over[1]!.omitted).toBeTrue()
  expect(over.map((file) => file.patch)).toEqual([longer.patch, next.patch])
  expect(diffStack(over).items).toHaveLength(REVIEW_LINE_LIMIT)
  expect(diffStack(over, new Set([0])).items).toHaveLength(1)
  const selected = (await prepareDiffFiles([next], true, () => true))!
  expect(selected[0]!.omitted).toBeUndefined()
  expect(selected[0]!.rawLines).toEqual(['still present'])
  expect(diffStack(selected).items).toHaveLength(2)
})

test('expanding a leading gap keeps the closest context, the residual gap and later headers', async () => {
  const patch = '@@ -1,21 +1,21 @@\n' + ' same\n'.repeat(20) + '-old\n+new\n'
  const first = (await prepareDiffFiles([{ label: 'a', patch }], true, () => true))![0]!
  const gap = first.rows[0]!
  if (gap.kind !== 'gap') throw new Error('Expected leading gap')
  const rawCount = REVIEW_LINE_LIMIT - first.rows.length - 4
  const second = { ...first, label: 'b', rows: [], rawLines: Array<string>(rawCount).fill('row') }
  const expanded = expandDiffFile([first, second], 0, gap.key, 'all')
  expect(expanded[0]!.rows[0]).toMatchObject({ kind: 'gap', end: gap.end - 2 })
  expect(expanded[0]!.rows[1]).toMatchObject({ kind: 'line', line: first.lines[gap.end - 2] })
  expect(expanded[0]!.truncated).toBeTrue()
  expect(diffStack(expanded).headers[1]).toBe(first.rows.length + 3)
  expect(diffStack(expanded).items).toHaveLength(REVIEW_LINE_LIMIT)
  expect(expandDiffFile(expanded, 0, gap.key, 'all')[0]!.rows).toEqual(expanded[0]!.rows)
})

import { expect, test } from 'bun:test'
import { diffStack, prepareDiffFiles, stickyFile } from './git-diff-stack'

test('workspace headers pin after scrolling and slide away as the next file arrives', async () => {
  const files = await prepareDiffFiles(
    ['a', 'b'].map((label) => ({ label, patch: 'Binary files differ' })),
    true,
    () => true,
  )
  const stack = diffStack(files!)
  const frames = new Map([
    [0, 0],
    [1, 36],
    [2, 100],
    [3, 136],
  ])
  expect(stack.headers).toEqual([0, 2])
  expect(stickyFile(stack, frames, 0, 0)).toBeNull()
  expect(stickyFile(stack, frames, 0, 1)).toEqual({ index: 0, offset: 0 })
  expect(stickyFile(stack, frames, 0, 64)).toEqual({ index: 0, offset: 0 })
  expect(stickyFile(stack, frames, 1, 80)).toEqual({ index: 0, offset: -16 })
  expect(stickyFile(stack, frames, 0, 100)).toBeNull()
  expect(stickyFile(stack, frames, 2, 120)).toEqual({ index: 1, offset: 0 })
  expect(stickyFile(stack, frames, 3, 156)).toEqual({ index: 1, offset: 0 })
  expect(stickyFile(stack, frames, 2, 55)).toEqual({ index: 0, offset: 0 })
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

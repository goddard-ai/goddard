import { diffFilePage, diffStack, prepareDiffFiles, preparePagedDiffFile } from './git-diff-stack'
import { expect, test } from 'bun:test'
import { commitBody } from './git-commit-text'
import {
  commitDisplay,
  commitForCheckout,
  commitView,
  type CommitRequest,
} from './git-commit-overview-state'

function request(): CommitRequest {
  return {
    client: {} as CommitRequest['client'],
    cwd: '/repo',
    local: true,
    githubBase: null,
    commit: {
      sha: '123456789',
      short_sha: '1234567',
      subject: 'Subject',
      body: '',
      author: 'A',
      author_email: '',
      authored_at: 0,
      additions: 1,
      deletions: 0,
    },
    restore() {},
  }
}
const files = [
  { path: null, lines: [], rows: [], label: 'first', patch: 'a' },
  { path: null, lines: [], rows: [], label: 'second', patch: 'b' },
]
test('another host or a reopened commit owns a fresh request even for the same SHA', () => {
  const old = request()
  for (const current of [request(), { ...old }]) {
    const view = commitView(commitView(null, { type: 'open', request: old }), {
      type: 'open',
      request: current,
    })
    expect(commitView(view, { type: 'loaded', request: old, files, completeContext: true })).toBe(
      view,
    )
    expect(commitView(view, { type: 'failed', request: old, error: 'old' })).toBe(view)
    expect(commitView(view, { type: 'close', request: old })).toBe(view)
    expect(commitView(view, { type: 'failed', request: current, error: 'offline' })?.error).toBe(
      'offline',
    )
  }
})
test('file selection stays within the active commit and resets on switch', () => {
  const owner = request()
  const loading = commitView(null, { type: 'open', request: owner })
  const loaded = commitView(loading, {
    type: 'loaded',
    request: owner,
    files,
    completeContext: true,
  })
  const selected = commitView(loaded, { type: 'select', request: owner, index: 1 })
  expect(selected?.selected).toBe(1)
  expect(commitView(selected, { type: 'select', request: owner, index: 2 })).toBe(selected)
  expect(commitView(selected, { type: 'open', request: request() })).toMatchObject({
    files: null,
    selected: 0,
    completeContext: false,
  })
  const closed = commitView(selected, { type: 'close', request: owner })
  expect(closed).toBeNull()
  expect(
    commitView(closed, { type: 'loaded', request: owner, files, completeContext: true }),
  ).toBeNull()
})

test('commit tree selections beyond the stack limit render their own headers and changes', async () => {
  const owner = request()
  const patch = '@@ -0,0 +1,50000 @@\n' + '+line\n'.repeat(50_000)
  const prepared = (await prepareDiffFiles(
    [
      { label: 'big', patch },
      { label: 'later', patch: 'Binary files differ' },
      { label: 'last.ts', patch: 'diff --git a/last.ts b/last.ts\n--- a/last.ts\n+++ b/last.ts\n@@ -1 +1 @@\n-before\n+after\n' },
    ],
    true,
    () => true,
  ))!
  expect(prepared[1]!.omitted).toBeTrue()
  const loaded = commitView(commitView(null, { type: 'open', request: owner }), {
    type: 'loaded',
    request: owner,
    files: prepared,
    completeContext: true,
  })
  const selected = commitView(loaded, { type: 'select', request: owner, index: 1 })!
  expect(selected.selected).toBe(1)
  const binary = (await preparePagedDiffFile(selected.files![1]!, true, () => true))!
  const page = diffFilePage(binary, 0)
  expect(diffStack([page]).items.map((item) => item.raw ?? item.row))
    .toEqual(['header', 'Binary files differ'])
  expect(diffStack([page], new Set([0])).items.map((item) => item.row)).toEqual(['header'])
  const last = commitView(selected, { type: 'select', request: owner, index: 2 })!
  const text = (await preparePagedDiffFile(last.files![last.selected]!, true, () => true))!
  const changes = diffFilePage(text, 0)
  expect(changes.path).toBe('last.ts')
  const stack = diffStack([changes])
  expect(stack.headers).toEqual([0])
  expect(stack.items.at(-1)?.row).toMatchObject({ kind: 'line', line: { text: 'after' } })
  expect(prepared[1]!.omitted).toBeTrue()
  expect(prepared[2]!.omitted).toBeTrue()
  expect(commitView(selected, { type: 'select', request: request(), index: 0 })).toBe(selected)
})
test('commit body folds wrapped lines and retains paragraphs', () => {
  expect(commitBody('first\r\nline\r\n\r\nnext\n')).toBe('first line\n\nnext')
})

test('jumping twice to the same collapsed file keeps it closed and requests two scrolls', () => {
  const owner = request()
  const send = (type: 'toggle' | 'select', index: number) => ({ type, request: owner, index })
  const loaded = commitView(commitView(null, { type: 'open', request: owner }), {
    type: 'loaded',
    request: owner,
    files,
    completeContext: true,
  })
  const partial = commitView(loaded, send('toggle', 1))
  const jump = commitView(commitView(partial, send('select', 1)), send('select', 1))
  expect(jump?.jump).toBe(2)
  expect(jump?.collapsed).toEqual(new Set([1]))
  const all = commitView(jump, { type: 'toggle', request: owner })
  expect(all?.collapsed).toEqual(new Set([0, 1]))
  expect(commitView(all, { type: 'toggle', request: owner })?.collapsed.size).toBe(0)
  expect(commitView(all, { type: 'toggle', request: request() })).toBe(all)
})

test('stack indexes visible headers and preserves expanded context across collapse', async () => {
  const owner = request()
  const patch = '@@ -1,21 +1,21 @@\n' + ' context\n'.repeat(20) + '-before\n+after\n'
  const prepared = await prepareDiffFiles(
    [
      { label: 'a', patch },
      { label: 'b', patch },
      { label: 'c', patch: 'Binary files differ' },
    ],
    true,
    () => true,
  )
  const loaded = commitView(commitView(null, { type: 'open', request: owner }), {
    type: 'loaded',
    request: owner,
    files: prepared!,
    completeContext: true,
  })
  const gap = prepared![0]!.rows.find((row) => row.kind === 'gap')!
  const expanded = commitView(loaded, {
    type: 'expand',
    request: owner,
    index: 0,
    key: gap.key,
    direction: 'all',
  })!
  expect(expanded.files![0]!.rows.length).toBeGreaterThan(prepared![0]!.rows.length)
  expect(expanded.files![1]).toBe(prepared![1])
  const closed = commitView(expanded, { type: 'toggle', request: owner, index: 0 })!
  const stack = diffStack(closed.files!, closed.collapsed)
  expect(stack.headers).toEqual([0, 1, 2 + prepared![1]!.rows.length])
  expect(stack.items.at(-1)?.row).toBe('raw')
  const reopened = commitView(closed, { type: 'toggle', request: owner, index: 0 })!
  const visible = diffStack(reopened.files!, reopened.collapsed)
  expect(visible.headers[1]).toBe(1 + expanded.files![0]!.rows.length)
  expect(new Set(visible.items.map((item) => item.key)).size).toBe(visible.items.length)
  expect(await prepareDiffFiles(files, true, () => false)).toBeNull()
})

test('a late origin cannot replace a reopened review or reset its selected file', () => {
  const old = request()
  const owner = { ...old, githubBase: undefined }
  const loading = commitView(null, { type: 'open', request: owner })
  const loaded = commitView(loading, {
    type: 'loaded',
    request: owner,
    files,
    completeContext: true,
  })
  const current = commitView(loaded, { type: 'select', request: owner, index: 1 })
  const githubBase = 'https://github.com/team/repo'
  expect(commitView(current, { type: 'origin', request: old, githubBase })).toBe(current)
  const linked = commitView(current, { type: 'origin', request: owner, githubBase })
  expect(linked?.githubBase).toBe(githubBase)
  expect(linked?.selected).toBe(1)
  expect(linked?.request).toBe(owner)
  expect(linked?.files).toBe(files)
})

test('a history commit belongs to its task, checkout and daemon independently of sidebar visibility', () => {
  const target = {
    ...request(),
    history: { taskId: 'task', search: true, fields: { current: { query: 'fix', allRefs: true } } },
  }
  const checkout = { client: target.client, cwd: target.cwd, taskId: 'task' }
  const view = commitView(null, { type: 'open', request: target })
  expect(commitForCheckout(view, checkout)).toBe(view)
  target.history.fields.current = { query: 'fix tree', allRefs: false }
  const loaded = commitView(view, { type: 'loaded', request: target, files, completeContext: true })
  expect(commitForCheckout(loaded, checkout)?.request.history?.fields.current).toEqual({
    query: 'fix tree',
    allRefs: false,
  })
  for (const changed of [
    { taskId: 'other' },
    { taskId: undefined },
    { cwd: '/other' },
    { client: request().client },
    { client: null },
  ]) {
    expect(commitForCheckout(view, { ...checkout, ...changed })).toBeNull()
  }
  const transcript = commitView(null, { type: 'open', request: { ...target, history: undefined } })
  expect(commitForCheckout(transcript, { ...checkout, taskId: undefined })).toBe(transcript)
})

test('the file tree distinguishes pending, failed, empty and loaded commit patches', () => {
  const target = request()
  const opening = commitView(null, { type: 'open', request: target })!
  expect(commitDisplay(opening)).toBe('loading')
  expect(
    commitDisplay(commitView(opening, { type: 'failed', request: target, error: 'offline' })!),
  ).toBe('failed')
  for (const patches of [[], files]) {
    const loaded = commitView(opening, {
      type: 'loaded',
      request: target,
      files: patches,
      completeContext: true,
    })!
    expect(commitDisplay(loaded)).toBe(patches.length ? 'ready' : 'empty')
    expect(loaded.selected).toBe(0)
  }
})

test('tree navigation follows the open commit through file jumps but never another opening of its SHA', () => {
  const owner = request()
  const loaded = commitView(commitView(null, { type: 'open', request: owner }), {
    type: 'loaded',
    request: owner,
    files,
    completeContext: true,
  })!
  const folders = { directories: new Set(['src', 'tests']), expanded: new Set(['tests']) }
  loaded.tree.rememberFolders(folders)
  loaded.tree.rememberOffset(122.5)
  const selected = commitView(loaded, { type: 'select', request: owner, index: 1 })!
  expect(selected.selected).toBe(1)
  expect(selected.tree.offset).toBe(122.5)
  expect(selected.tree.folders).toEqual(folders)
  const reopened = commitView(selected, { type: 'open', request: { ...owner } })!
  selected.tree.rememberOffset(80)
  expect(reopened.tree.offset).toBe(0)
  expect(reopened.tree.folders).toBeNull()
  expect(reopened.selected).toBe(0)
})

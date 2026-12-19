import { expect, test } from 'bun:test'
import { commitView, commitBody, type CommitRequest } from './git-commit-overview-state'

function request(): CommitRequest {
  return {
    client: {} as CommitRequest['client'],
    cwd: '/repo',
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
  { label: 'first', patch: 'a' },
  { label: 'second', patch: 'b' },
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
test('commit body folds wrapped lines and retains paragraphs', () => {
  expect(commitBody('first\r\nline\r\n\r\nnext\n')).toBe('first line\n\nnext')
})

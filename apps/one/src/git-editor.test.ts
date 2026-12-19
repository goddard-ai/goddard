import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import { preferredFileApp, editorLineURL, editorLine, commitEditorPath } from './git-editor'
import { reviewPath } from './workspace-review-data'

test('saved editor, first available editor, saved app, then system default', () => {
  const apps = ['finder', 'zed', 'xcode'].map((id) => ({ id }))
  expect(preferredFileApp(apps, 'xcode')).toBe(apps[2])
  expect(preferredFileApp(apps, 'finder')).toBe(apps[1])
  expect(preferredFileApp(apps, 'cursor')).toBe(apps[1])
  expect(preferredFileApp(apps.slice(0, 1), 'finder')).toBe(apps[0])
  expect(preferredFileApp(apps.slice(0, 1), null)).toBeUndefined()
})
test('line links encode special path characters and use registered editor schemes', () => {
  for (const id of ['vscode', 'cursor', 'zed', 'devin']) {
    expect(editorLineURL(id, '/repo/a #?%/é.ts', 17)).toBe(
      (id === 'devin' ? 'windsurf' : id) + '://file/repo/a%20%23%3F%25/%C3%A9.ts:17',
    )
  }
  expect(editorLineURL('xcode', '/repo/a', 2)).toBeNull()
  expect(editorLineURL('zed', '/repo/a')).toBeNull()
})
test('postimage lines take priority, deleted lines use the preimage, hunk headers never open', () => {
  const row = { text: '', oldLine: 7, newLine: 9 }
  expect(editorLine({ ...row, kind: 'context' })).toBe(9)
  expect(editorLine({ ...row, kind: 'remove', newLine: null })).toBe(7)
  expect(editorLine({ ...row, kind: 'hunk' })).toBeNull()
})
test('open the rename destination and never interpret a fallback label as a path', () => {
  expect(reviewPath('diff --git a/a b/b\nrename from a\nrename to b')).toBe('b')
  expect(reviewPath('diff --git a/foo b/bar')).toBeNull()
  expect(reviewPath('Changes')).toBeNull()
})
test('remote and obsolete commit requests cannot launch local editors', async () => {
  let calls = 0
  const client = {
    request: async () => {
      calls++
      return {
        type: 'workspace',
        result: { type: 'branchMetadata', snapshot: { repository: '/repo' } },
      }
    },
  } as unknown as WakuClient
  const request = { local: true, client, cwd: '/repo/subdir' }
  expect(await commitEditorPath({ ...request, local: false }, 'a', () => true)).toBeNull()
  expect(calls).toBe(0)
  let current = true
  const target = commitEditorPath(request, 'a', () => current)
  current = false
  expect(await target).toBeNull()
  expect(await commitEditorPath(request, 'a', () => true)).toBe('/repo/a')
  await expect(commitEditorPath(request, '../outside', () => true)).rejects.toThrow()
})

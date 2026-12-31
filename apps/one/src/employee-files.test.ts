import { expect, test } from 'bun:test'
import type { WakuClient } from '@waku/client'
import {
  employeeDocument,
  employeeFileLink,
  employeeFileOwner,
  openEmployeeDocument,
  retainEmployeeDocuments,
} from './employee-files'
import { encodePanelLayout } from './panel-layout'
import { openEmployeeTab } from './employee-panel'
import { closePanelTab } from './panel-tabs'

const task = {
  id: 'worker',
  project_id: 'repo',
  workspace: { kind: 'worktree', name: 'fix', path: '/work/fix' },
} as const
const owner = employeeFileOwner(task, '/repo', 'ssh')!
const chat = {
  scope: 'boss',
  id: 'chat',
  visit: 'visit',
  taskId: task.id,
  kind: 'employee',
} as const
const tabs = openEmployeeTab({ tabs: [], selected: {} }, chat)

test('employee links stay in the employee checkout and preserve line and heading destinations', () => {
  expect(employeeFileLink(owner, 'src/a%20b.ts:7:2', false)).toMatchObject({
    kind: 'file',
    target: { root: '/work/fix', path: 'src/a b.ts', position: { line: 7, column: 2 } },
  })
  expect(employeeFileLink(owner, 'docs/read.md#notes', true)).toMatchObject({
    kind: 'file',
    target: { root: '/work/fix', path: 'docs/read.md', position: { heading: 'notes' } },
  })
  expect(employeeFileLink(owner, 'file:///work/fix/file.ts#L9', false)).toMatchObject({
    kind: 'file',
    target: { path: 'file.ts', position: { line: 9 } },
  })
  const local = employeeFileOwner({ ...task, workspace: { kind: 'local' } }, '/repo', 'local')!
  expect(employeeFileLink(local, 'src/index.ts', true)).toMatchObject({ target: { root: '/repo' } })
  expect(employeeFileLink(owner, 'https://example.test/a', false)).toEqual({ kind: 'external' })
})

test('relative traversal and unverified paths on SSH never escape into local file handlers', async () => {
  for (const path of [
    '../outside.ts',
    '%2e%2e/private.md',
    '/repo/secret.md',
    'file:///other/file.ts',
    'file://host/share',
  ]) {
    expect(employeeFileLink(owner, path, false)).toEqual({ kind: 'blocked' })
  }
  const link = employeeFileLink(owner, '/other/file.ts:9', false, true)
  if (link.kind !== 'file') throw new Error('Expected resolved document')
  expect(await employeeDocument({} as WakuClient, owner, link, () => true)).toMatchObject({
    editor: { daemon: 'ssh', cwd: '/other', taskId: 'worker' },
    target: { root: '/other', path: 'file.ts', position: { line: 9 } },
  })
})

test('employee document resolution uses its own repository and drops late metadata replies', async () => {
  const link = employeeFileLink(owner, 'src/index.ts:3', false)
  if (link.kind !== 'file') throw new Error('Expected employee file')
  let current = true
  const client = {
    request: async (command: unknown) => {
      expect(command).toMatchObject({
        operation: { type: 'inspectBranchMetadata', cwd: '/work/fix', identity_only: true },
      })
      return {
        type: 'workspace',
        result: { type: 'branchMetadata', snapshot: { repository: '/work' } },
      }
    },
  } as unknown as WakuClient
  const pending = employeeDocument(client, owner, link, () => current)
  current = false
  expect(await pending).toBeUndefined()
  const opened = await employeeDocument(client, owner, link, () => true)
  expect(opened).toMatchObject({
    editor: owner.editor,
    target: { path: 'fix/src/index.ts', position: { line: 3 } },
  })
})

test('employee documents reuse tabs, isolate hosts, and never serialize as Boss files', () => {
  const first = {
    source: 'worktree',
    path: 'main.ts',
    position: { line: 1, column: 1, id: 'first' },
  } as const
  const next = { ...first, position: { line: 8, column: 1, id: 'next' } }
  const local = employeeFileOwner(task, '/repo', 'local')!
  const opened = openEmployeeDocument(tabs, 'boss', owner.key, owner.editor, first)
  const other = openEmployeeDocument(opened, 'another', local.key, local.editor, first)
  const state = openEmployeeDocument(other, 'boss', owner.key, owner.editor, next)
  expect(state.tabs).toHaveLength(3)
  expect(state.tabs[1]).toMatchObject({ file: { target: next }, editor: owner.editor })
  expect(state.tabs[2]).toMatchObject({ file: { target: first }, editor: local.editor })
  expect(
    JSON.parse(
      encodePanelLayout(
        {
          scope: 'boss',
          storageScope: 's',
          treeScope: 's',
          task: 'boss',
          cwd: '/boss',
          local: true,
        },
        state.tabs,
        state.selected.boss,
        undefined,
      ),
    ).surfaces,
  ).toEqual([])
  const closed = closePanelTab(state, state.tabs[1]!)
  expect(closed.selected.boss).toBe(chat.id)
  expect(retainEmployeeDocuments(state, 'boss', () => local)).toEqual(closed)
  expect(retainEmployeeDocuments(state, 'boss', () => owner)).toBe(state)
})

test('archival, adoption and planned worktrees cannot redirect edits to the project checkout', () => {
  for (const session of [
    { ...task, archived_at: 1 },
    { ...task, workspace: { ...task.workspace, adoptedBy: 'new' } },
    { ...task, workspace: { kind: 'newWorktree' as const } },
  ]) {
    expect(employeeFileOwner(session, '/repo', 'ssh')).toBeUndefined()
  }
  expect(employeeFileLink(undefined, 'src/app.ts', true)).toEqual({ kind: 'blocked' })
  expect(employeeFileOwner({ ...task, incognito: true }, '/repo', 'ssh')?.key).not.toBe(owner.key)
})

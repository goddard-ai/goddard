import { expect, test } from 'bun:test'
import { sidebarDraftPreview, sidebarTaskDetail } from './sidebar-task-detail'

test('draft previews flatten unsent text and hide for selection or a disabled preference', () => {
  expect(sidebarDraftPreview('  first\n\tsecond   line  ', false, true)).toBe('first second line')
  expect(sidebarDraftPreview('  \n ', false, true)).toBe('')
  expect(sidebarDraftPreview('unsent', true, true)).toBe('')
  expect(sidebarDraftPreview('unsent', false, false)).toBe('')
})

test('date rows show project, chat, and remote host context', () => {
  expect(sidebarTaskDetail({}, { name: 'Goddard', projectless: false }, false)).toEqual({
    label: 'Goddard',
    icon: 'folder',
    worktree: false,
  })
  expect(sidebarTaskDetail({}, { name: 'temp', projectless: true }, false)).toEqual({
    label: 'Chat',
    icon: 'chat',
    worktree: false,
  })
  expect(
    sidebarTaskDetail({}, { name: 'Goddard', projectless: false }, false, {
      name: 'Build host',
      status: 'Password required',
      showHost: true,
    }),
  ).toEqual({ label: 'Goddard · Build host · Password required', icon: 'server', worktree: false })
  expect(sidebarTaskDetail({}, null, false)?.label).toBe('Unknown Project')
})

test('project rows show the worktree name or planned base, preserving the worktree marker', () => {
  const project = { name: 'Goddard', projectless: false }
  expect(
    sidebarTaskDetail(
      { workspace: { kind: 'worktree', path: '/w', name: 'branch' } },
      project,
      true,
    ),
  ).toEqual({ label: 'branch', icon: 'branch', worktree: true })
  expect(
    sidebarTaskDetail({ workspace: { kind: 'newWorktree', baseBranch: 'main' } }, project, true)
      ?.label,
  ).toBe('main')
  expect(sidebarTaskDetail({ workspace: { kind: 'local' } }, project, true)).toBeNull()
  expect(
    sidebarTaskDetail({ workspace: { kind: 'local' } }, { ...project, branch: 'feature' }, true),
  ).toEqual({ label: 'feature', icon: 'branch', worktree: false })
})

test('friend sender name takes precedence over project detail', () => {
  expect(
    sidebarTaskDetail(
      { friend_peer_id: 'peer', friend_peer_name: 'Alec' },
      { name: 'Repo', projectless: false },
      false,
    ),
  ).toEqual({ label: 'Alec', icon: 'user', worktree: false })
})

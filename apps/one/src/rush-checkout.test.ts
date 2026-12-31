import { expect, test } from 'bun:test'
import { rushCheckout } from './rush-checkout'

const task = { id: 'rush', project_id: 'p' }
const projects = [{ id: 'p', path: '/repo' }]
const workspace = { kind: 'worktree' as const, path: '/linked', baseBranch: 'dev' }

test('Rush uses the overlay checkout and keeps local and remote locks separate', () => {
  const catalog = () => ({
    projects,
    sessions: [
      { ...task, id: 'covered' },
      { ...task, workspace },
    ],
  })
  const local = rushCheckout(task, { daemon: 'local' }, catalog)
  expect(local?.target).toMatchObject({ cwd: '/linked', daemon: 'local', base: 'dev' })
  expect(local?.current()).toBe(true)
  const remote = rushCheckout(task, { hostId: 'east' }, catalog)
  expect(remote?.target.daemon).toBe(JSON.stringify(['remote', 'east', 'p']))
  expect(remote?.target.daemon).not.toBe(
    rushCheckout(task, { hostId: 'west' }, catalog)?.target.daemon,
  )
})

test('Rush invalidates stale edits on disconnect, transfer, archive or checkout change', () => {
  let catalog: ReturnType<Parameters<typeof rushCheckout>[2]> = {
    projects,
    sessions: [{ ...task, workspace }],
  }
  const visit = rushCheckout(task, { daemon: 'local' }, () => catalog)
  expect(visit?.current()).toBe(true)
  for (const row of [
    { ...task, workspace, archived_at: 1 },
    { ...task, workspace: { ...workspace, adoptedBy: 'other' } },
    { ...task, workspace: { ...workspace, baseBranch: 'main' } },
    { ...task, workspace: { ...workspace, branch: 'other' } },
    { ...task, workspace: { ...workspace, borrowed: true } },
    { ...task, workspace: { ...workspace, path: '/moved' } },
    { ...task, workspace, incognito: true },
    { ...task, workspace, project_id: 'other' },
    task,
  ]) {
    catalog = { projects, sessions: [row] }
    expect(visit?.current()).toBe(false)
  }
  catalog = { projects: [{ id: 'p', path: '/new' }], sessions: [{ ...task, workspace }] }
  expect(visit?.current()).toBe(false)
  catalog = null
  expect(visit?.current()).toBe(false)
})

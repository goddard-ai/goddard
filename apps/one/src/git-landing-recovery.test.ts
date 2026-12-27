import { expect, test } from 'bun:test'
import type { LandingJob, WakuClient } from '@waku/client'
import {
  checkLandingQueue,
  landingResolutionPrompt,
  legacyConflict,
  mergeLandingInstead,
  ownsLandingConflict,
} from './git-landing-recovery'

const conflict = { base: 'dev', in_progress: 'rebase' as const, files: ['a.ts'] }
test('landing recovery requires the original task and checkout, including on reopened panels', () => {
  const job = {
    kind: 'land',
    state: 'finished',
    cwd: '/branch',
    taskId: 'task',
    result: { type: 'land', outcome: { conflict } },
  } as LandingJob
  expect(ownsLandingConflict(job, 'task', '/branch')).toBe(true)
  expect(ownsLandingConflict(job, 'other', '/branch')).toBe(false)
  expect(ownsLandingConflict(job, 'task', '/other')).toBe(false)
  expect(ownsLandingConflict({ ...job, kind: 'submit' }, 'task', '/branch')).toBe(false)
  const saved = JSON.stringify({ taskId: 'task', conflict })
  expect(legacyConflict(saved, 'task')).toEqual(conflict)
  expect(legacyConflict(saved, 'other')).toBeNull()
  expect(legacyConflict('Landing onto dev stopped on conflicts.', 'task')).toBeNull()
})
function fixture() {
  const calls: string[] = []
  const state = { current: true, ack: true, base: 'dev', head: 'abc', afterAbort: () => {} }
  const client = {
    connected: true,
    async request({ operation }: any, id: string) {
      expect(id).toBe('task')
      expect(operation.cwd).toBe('/branch')
      calls.push(operation.type)
      const reply = (result: unknown) => ({ type: 'workspace', result })
      if (operation.type === 'inspectBranchMetadata')
        return reply({
          type: 'branchMetadata',
          snapshot: { detached_head: state.head, current: null },
        })
      if (operation.type === 'abortSync') {
        state.afterAbort()
        return reply({ type: state.ack ? 'ack' : 'unknown' })
      }
      expect(operation.base).toBe('dev')
      return reply({ type: 'gitPanel', snapshot: { land_target: { branch: state.base } } })
    },
  } as unknown as WakuClient
  const run = () =>
    mergeLandingInstead(
      client,
      'task',
      '/branch',
      conflict,
      () => state.current,
      () => calls.push('acknowledged'),
      async (base) => {
        calls.push('land:' + base)
        return { alreadyLanded: { base } }
      },
    )
  return { run, state, calls }
}
test('aborts the rebase, verifies the resolved target and submits one merge landing', async () => {
  const f = fixture()
  expect(await f.run()).toEqual({ alreadyLanded: { base: 'dev' } })
  expect(f.calls).toEqual([
    'inspectBranchMetadata',
    'abortSync',
    'acknowledged',
    'inspectGitPanel',
    'land:dev',
  ])
})
test('no merge after a stale selection, missing abort acknowledgement or changed target', async () => {
  for (const mode of ['head', 'ack', 'visit', 'base']) {
    const f = fixture()
    if (mode === 'head') f.state.head = ''
    if (mode === 'ack') f.state.ack = false
    if (mode === 'visit')
      f.state.afterAbort = () => {
        f.state.current = false
      }
    if (mode === 'base') f.state.base = 'other'
    await expect(f.run()).rejects.toThrow()
    expect(f.calls.some((op) => op.startsWith('land:'))).toBe(false)
    if (mode === 'head') expect(f.calls).not.toContain('abortSync')
  }
})

test('a newer job on the task or checkout supersedes an old conflict before abort', async () => {
  const job = {
    id: 'first',
    queueId: 'q',
    sequence: 1,
    taskId: 'task',
    cwd: '/branch',
    state: 'finished',
  } as LandingJob
  const next = { ...job, id: 'second', sequence: 2, taskId: 'other', cwd: '/other' }
  const snapshot = { queueId: 'q', jobs: [job, next] }
  const client = {
    request: async () => ({ type: 'workspace', result: { type: 'landingQueue', snapshot } }),
  } as unknown as WakuClient
  await checkLandingQueue(client, job)
  snapshot.jobs = [job, { ...next, cwd: job.cwd }]
  await expect(checkLandingQueue(client, job)).rejects.toThrow('queue changed')
  snapshot.jobs = [job, { ...next, taskId: job.taskId }]
  await expect(checkLandingQueue(client, job)).rejects.toThrow('queue changed')
  snapshot.jobs = [{ ...job, taskId: 'other' }]
  await expect(checkLandingQueue(client, job)).rejects.toThrow('queue changed')
  snapshot.jobs = []
  await expect(checkLandingQueue(client, job)).rejects.toThrow('queue changed')
})

test('resolution drafts explain how to finish landing for both checked-out and unattached bases', () => {
  for (const in_progress of ['merge', 'rebase'] as const) {
    const prompt = landingResolutionPrompt({ ...conflict, in_progress, base: 'release/next' })
    expect(prompt.includes('git rebase --continue')).toBe(in_progress === 'rebase')
    expect(prompt.includes('complete the merge')).toBe(in_progress === 'merge')
    expect(prompt).toContain('git worktree list')
    expect(prompt).toContain('git -C <path> merge --ff-only HEAD')
    expect(prompt).toContain('git branch -f release/next HEAD')
    expect(prompt).toContain('Do not switch branches in that other checkout.')
  }
})

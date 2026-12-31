import { existingCheckoutReply } from './existing-checkout.fixture'
import { expect, test } from 'bun:test'
import {
  readComposerPreferences,
  type AgentSession,
  type SyncAlertInfo,
  type WakuClient,
} from '@waku/client'
import {
  matchesSyncAlert,
  resolutionDraft,
  startFriendResolution,
  syncAlertText,
  syncNotices,
} from './friend-sync-alerts'

const conflict: SyncAlertInfo = {
  id: 'alert',
  linkId: 'link',
  atMs: 1,
  peerName: 'Peer',
  branch: 'dev',
  repoPath: '/repo',
  worktreePath: '/trees/topic',
  tempWorktree: false,
  kind: 'conflict',
  inProgress: 'merge',
  files: ['file one', 'src/app.ts'],
}
const prefs = readComposerPreferences(null, 'test')
test('alerts distinguish dirty checkouts, notify once per ID and match peer and branch', () => {
  const skipped: SyncAlertInfo = {
    ...conflict,
    id: 'skipped',
    kind: 'refusedDirtyWorktree',
    inProgress: null,
  }
  expect(syncNotices(new Set(['alert']), [conflict, skipped])).toEqual([
    'Sync skipped on dev — uncommitted changes',
  ])
  expect(matchesSyncAlert(conflict, 'DEV peer')).toBe(true)
  expect(matchesSyncAlert(conflict, 'unrelated')).toBe(false)
  expect(syncAlertText(conflict).hint).toBe(
    '2 conflicted files — the merge is stopped in /trees/topic.',
  )
  expect(syncAlertText(skipped).title).toBe('Sync skipped on dev')
  expect(() => resolutionDraft(skipped, 'project', prefs)).toThrow()
})
test('resolution tasks use the correct checkout and never include existing draft attachments', () => {
  const linked = resolutionDraft(conflict, 'project', prefs)
  expect(linked.task.workspace).toEqual({
    kind: 'worktree',
    name: 'topic',
    branch: 'dev',
    baseBranch: null,
    adoptedBy: null,
    borrowed: false,
    path: '/trees/topic',
  })
  expect(linked.text).toContain('git merge --continue')
  expect(linked.text).toEndWith('- file one\n- src/app.ts')
  expect(linked.attachments).toEqual([])
  for (const alert of [
    { ...conflict, tempWorktree: true },
    { ...conflict, worktreePath: '/repo' },
  ]) {
    const prepared = resolutionDraft({ ...alert, inProgress: 'rebase' }, 'project', prefs)
    expect(prepared.task.workspace).toEqual({ kind: 'local' })
    expect(prepared.text).toContain(alert.worktreePath)
    expect(prepared.text).toContain('git rebase --continue')
  }
})

function fixture() {
  const state = {
    alerts: [conflict],
    saved: undefined as AgentSession | undefined,
    afterSave: () => {},
    prompts: 0,
    loseAck: false,
  }
  const client = {
    connected: true,
    async request(cmd: any) {
      const checkout = existingCheckoutReply(cmd)
      if (checkout) return checkout
      switch (cmd.type) {
        case 'getFriends':
          return { type: 'friends', state: { syncAlerts: state.alerts } }
        case 'loadTaskState':
          return { type: 'taskState', projects: [{ id: 'project', path: '/repo' }], sessions: [] }
        case 'saveTaskState':
          state.saved = cmd.sessions[0]
          state.afterSave()
          return { type: 'taskStateSaved', sessions: cmd.sessions }
        case 'hydrateSession':
          return { type: 'session', session: state.saved }
        case 'attachSession':
          return { type: 'sessionRuntime', runtimeId: 'rt' }
        case 'workspace':
          return { type: 'workspace', result: { type: 'ack' } }
        case 'promptWithConfiguration':
          state.prompts++
          if (state.loseAck) throw new Error('lost')
          return { type: 'ack' }
        default:
          throw new Error(cmd.type)
      }
    },
  } as unknown as WakuClient
  const saved: AgentSession[] = []
  return {
    state,
    saved,
    start: () =>
      startFriendResolution(
        client,
        conflict,
        prefs,
        () => true,
        (t) => saved.push(t),
      ),
  }
}
test('stale alerts cannot create or submit a conflict task', async () => {
  const old = fixture()
  old.state.alerts = []
  await expect(old.start()).rejects.toThrow('no longer current')
  expect(old.saved).toHaveLength(0)
  const changed = fixture()
  changed.state.afterSave = () => {
    changed.state.alerts = [{ ...conflict, branch: 'other' }]
  }
  await expect(changed.start()).rejects.toThrow('no longer current')
  expect(changed.saved).toHaveLength(1)
  expect(changed.state.prompts).toBe(0)
})
test('a lost prompt acknowledgement preserves the new task and never resends', async () => {
  const f = fixture()
  f.state.loseAck = true
  await expect(f.start()).rejects.toThrow()
  expect(f.saved).toHaveLength(1)
  expect(f.state.prompts).toBe(1)
})

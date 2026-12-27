import { expect, test } from 'bun:test'
import type { SharedProjectInfo, IncomingShareInfo, SyncLinkInfo } from '@waku/client'
import { sharingRows, syncChange } from './friend-sharing'

const link: SyncLinkInfo = {
  id: 'link-1',
  peerId: 'first',
  peerName: 'Test',
  originUrl: 'origin',
  repoPath: '/a/source/demo',
  autoPush: false,
  enabledBranches: ['main', 'paused'],
  pausedBranches: ['paused'],
  peerSyncEnabled: false,
  createdAtMs: 1,
}

test('sharing uses peer and checkout identity, not a common origin or label', () => {
  const projects = ['/a/source/demo', '/b/source/demo', '/temporary/demo'].map((path, i) => ({
    path,
    id: String(i),
    name: 'demo',
    temporary: i === 2,
  }))
  const shared: SharedProjectInfo = {
    peerId: 'first',
    peerName: 'Test',
    repoPath: projects[0]!.path,
    originUrl: 'origin',
    projectName: 'demo',
    shareSessions: true,
    sharedAtMs: 1,
    peerSyncEnabled: false,
  }
  const incoming: IncomingShareInfo = {
    peerId: 'first',
    peerName: 'Test',
    projectName: 'demo',
    originUrl: 'origin',
    matchedPath: null,
    matchedProjectName: null,
    syncEnabled: false,
    shareSessions: false,
    receivedAtMs: 1,
  }
  const rows = sharingRows(
    projects,
    {
      sharedProjects: [{ ...shared, peerId: 'other', repoPath: projects[1]!.path }, shared],
      incomingShares: [incoming, { ...incoming, peerId: 'other' }],
      syncLinks: [{ ...link, peerId: 'other' }, link],
    },
    'first',
  )
  expect(rows.local.map((row) => row.label)).toEqual(['a/source/demo', 'b/source/demo'])
  expect(rows.local.map((row) => row.share)).toEqual([shared, undefined])
  expect(rows.incoming).toEqual([incoming])
  expect(rows.links).toEqual([link])
})

test('auto-push and individual branch edits preserve unrelated settings', () => {
  expect(syncChange(link)).toEqual({
    type: 'setFriendSyncConfig',
    linkId: 'link-1',
    autoPush: true,
    enabledBranches: ['main', 'paused'],
  })
  expect(syncChange(link, 'dev')).toEqual({
    type: 'setFriendSyncConfig',
    linkId: 'link-1',
    autoPush: false,
    enabledBranches: ['dev', 'main', 'paused'],
  })
  expect(syncChange({ ...link, autoPush: true }, 'main')).toMatchObject({
    autoPush: true,
    enabledBranches: ['paused'],
  })
  expect(link.enabledBranches).toEqual(['main', 'paused'])
})

test('only an enabled paused branch triggers an explicit sync', () => {
  expect(syncChange(link, 'paused')).toEqual({
    type: 'friendSyncNow',
    linkId: 'link-1',
    branch: 'paused',
  })
  expect(syncChange({ ...link, enabledBranches: [] }, 'paused')).toMatchObject({
    type: 'setFriendSyncConfig',
    enabledBranches: ['paused'],
  })
})

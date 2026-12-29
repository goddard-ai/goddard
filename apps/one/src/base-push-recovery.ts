import { WakuRpcError } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'
import { invalidateCheckout } from './workspace-invalidation'
import { BasePushFailure, pushLandedBase } from './landed-push-action'
import { beginGitOperation, gitPanelFor, watchGitCheckout } from './git-operation'
import { recordSyncConflict, replaceSyncRecord } from './git-sync'
import {
  loadSyncTargets,
  pickerConflict,
  type PickerConflict,
  type SyncScope,
} from './palette-sync'
import { claimRemoteGitOwner, remoteGitOwnerMatches } from './remote-git-owner'

export async function retryBasePush(
  scope: SyncScope,
  failure: BasePushFailure,
  merge: boolean,
  storage: Storage,
  locale: DesktopLocale = 'en',
): Promise<PickerConflict | string> {
  const { client, cwd, daemon, remoteOwner } = scope
  const { base, upstream } = failure
  const origin = JSON.stringify([daemon, cwd])
  const visit = watchGitCheckout(client, scope.current)
  // The daemon syncs the checkout holding the base, which can be a sibling
  // of the task worktree. Keep both locked through the final push.
  const locks: Array<() => void> = []
  const owned = (key: string) =>
    remoteOwner === undefined || (!!remoteOwner && remoteGitOwnerMatches(storage, key, remoteOwner))
  const clear = (key: string) =>
    owned(key) &&
    ['pending-sync', 'pending-commit', 'legacy-landing'].every(
      (name) => storage.getItem('goddard.one.' + name + ':' + key) === null,
    )
  function lock(key: string) {
    const panel = gitPanelFor(key)
    if (!clear(key) || (panel && !panel.available()))
      throw new Error('Another Git operation needs attention.')
    const finish = beginGitOperation(key)
    if (!finish) throw new Error('Another Git operation is still running.')
    locks.push(() => {
      finish()
      panel?.changing(false)
    })
    panel?.changing(true)
  }
  const affected = new Set<string>()
  let target = origin
  const current = () => client.connected && visit.current() && clear(origin) && clear(target)
  function check() {
    if (!current()) throw new Error('The selected checkout or pending sync changed.')
  }
  try {
    if (failure.client !== client || failure.cwd !== cwd)
      throw new Error('The selected checkout changed.')
    check()
    lock(origin)
    if (failure.kind !== 'push') {
      const branches = await loadSyncTargets(scope, true)
      check()
      const branch = branches?.find((item) => item.branch === base)
      if (!branch)
        throw new BasePushFailure(
          'sync',
          client,
          cwd,
          base,
          upstream,
          '`' + base + '` is not checked out anywhere — sync it from its own checkout',
        )
      if (branch.upstream !== upstream)
        throw new Error('The upstream changed. Review the push target.')
      target = JSON.stringify([daemon, branch.cwd])
      if (target !== origin) {
        if (
          remoteOwner !== undefined &&
          (!remoteOwner || claimRemoteGitOwner(storage, target, remoteOwner) !== 'ready')
        )
          throw new Error('Check the remote checkout owner before syncing.')
        lock(target)
      }
      check()
      // A lost reply can leave a sibling checkout in a detached rebase. Store
      // the attempt before dispatch so reopening that checkout requires review.
      const key = 'goddard.one.pending-sync:' + target
      const attempt = {
        attempt: crypto.randomUUID(),
        target: { branch: base, upstream },
        picker: cwd,
      }
      const receipt = JSON.stringify(attempt)
      const uncertain = 'Could not confirm the sync. Check ' + branch.cwd + ' before retrying.'
      replaceSyncRecord(storage, key, null, receipt)
      if (storage.getItem(key) !== receipt) throw new Error('Could not save the pending sync.')
      affected.add(cwd)
      affected.add(branch.cwd)
      const response = await client
        .request({
          type: 'workspace',
          operation: { type: 'syncBase', cwd, base, strategy: merge ? 'merge' : 'rebase' },
        })
        .catch((cause) => {
          if (!(cause instanceof WakuRpcError) || visit.interrupted() || !owned(target))
            throw new Error(uncertain, { cause })
          // A daemon rejection can still use the normal Sync and retry dialog.
          replaceSyncRecord(storage, key, receipt, null)
          throw new BasePushFailure('sync', client, cwd, base, upstream, cause.message)
        })
      if (
        response.type !== 'workspace' ||
        response.result.type !== 'syncBase' ||
        visit.interrupted() ||
        !owned(target)
      )
        throw new Error(uncertain)
      const { checkout, outcome } = response.result
      affected.add(checkout)
      if (checkout !== branch.cwd)
        throw new Error('The base checkout changed. Check ' + checkout + ' before retrying.')
      if (typeof outcome === 'object' && 'conflict' in outcome) {
        await recordSyncConflict(
          client,
          checkout,
          storage,
          key,
          receipt,
          { ...attempt, conflict: outcome.conflict },
          () => !visit.interrupted() && owned(target),
        )
        const conflict = pickerConflict(scope, checkout, storage)
        if (!conflict) throw new Error('Sync stopped on conflicts in ' + checkout + '.')
        return conflict
      }
      if (outcome !== 'clean' && outcome.upToDate?.upstream !== upstream)
        throw new Error('The upstream changed. Review the push target.')
      replaceSyncRecord(storage, key, receipt, null)
      check()
    }
    affected.add(cwd)
    const pushed = await pushLandedBase(client, cwd, base, upstream, current, undefined, {
      storage,
      origin,
    })
    return pushed
      ? desktopText(locale, 'push_base.pushed', { base, upstream })
      : desktopText(locale, 'push_base.up_to_date', { base, upstream })
  } finally {
    visit.stop()
    for (const release of locks.reverse()) release()
    for (const path of affected) invalidateCheckout(client, path)
  }
}

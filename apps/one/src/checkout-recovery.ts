import { observedLanding, type WakuClient } from '@waku/client'
import { pendingLandingConflict } from './git-landing-recovery'

export function rewindRecordKey(scope: string, taskId: string) {
  return `goddard.one.rewind.v1:${encodeURIComponent(scope)}:${taskId}`
}

// A worktree may be shared. Git journals belong to the checkout, while
// landing conflict acknowledgements are tied to individual jobs.
export function checkoutNeedsRecovery(
  client: WakuClient,
  storage: Pick<Storage, 'getItem'>,
  git: { daemon: string; remoteScope?: string },
  cwd: string,
  ids: readonly string[],
) {
  const checkout = JSON.stringify([git.daemon, cwd])
  if (['pending-commit', 'pending-sync', 'legacy-landing'].some(
    name => storage.getItem('goddard.one.' + name + ':' + checkout) !== null,
  )) return true
  return ids.some(id => {
    const landing = observedLanding(client, id, cwd)
    return !!landing && (
      landing.phase !== 'known' ||
      landing.job?.state === 'queued' ||
      landing.job?.state === 'running' ||
      !!pendingLandingConflict(storage, landing, git.daemon, cwd, id, git.remoteScope, client)
    )
  })
}

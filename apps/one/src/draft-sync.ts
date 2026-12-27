import type { WakuClient } from '@waku/client'
import { inspectBranches } from './branch-choice'
import { desktopText, type DesktopLocale } from './desktop-language'
import { refreshUpstream } from './upstream-refresh'
import { subscribeWorkspaceInvalidation } from './workspace-invalidation'

export type DraftTarget = {
  client: WakuClient
  cwd: string
  planned?: { baseBranch?: string | null }
}
export type Divergence = {
  head: string | null
  base: string
  planned: boolean
  upstream: string
  ahead: number
  behind: number
}

export async function readDraftSync(
  { client, cwd, planned }: DraftTarget,
  fetch?: (base: string) => void,
): Promise<Divergence | null> {
  const snapshot = await inspectBranches(client, cwd)
  if (!snapshot) return null
  const head = snapshot.current
  const base = planned ? (planned.baseBranch ?? snapshot.default_branch) : head
  if (!base) return null
  let upstream, ahead, behind
  if (base === head) {
    if (!snapshot.upstream) return null
    ;({ name: upstream, ahead, behind } = snapshot.upstream)
    if (upstream.includes('/')) fetch?.(base)
  } else {
    fetch?.(base)
    const reply = await client.request({
      type: 'workspace',
      operation: { type: 'basePushState', cwd, base },
    })
    if (reply.type !== 'workspace' || reply.result.type !== 'basePushState') return null
    const state = reply.result.state
    upstream = state.upstream
    ahead = state.ahead ?? 0
    behind = state.behind ?? 0
  }
  if (!upstream || (!ahead && !behind)) return null
  return { head, base, planned: !!planned, upstream, ahead, behind }
}

export function draftSyncScript(
  { base, head, upstream, ahead, behind }: Divergence,
  merge: boolean,
) {
  if (base === head)
    return behind
      ? 'git -c core.editor=true -c sequence.editor=true pull ' +
          (merge ? '--no-rebase' : '--rebase')
      : 'git push'
  const slash = upstream.indexOf('/')
  if (slash <= 0 || (ahead && behind)) return null
  const remote = upstream.slice(0, slash)
  const branch = upstream.slice(slash + 1)
  // The user's login shell sources this script. Only emit portable literal
  // arguments, excluding Git options and force/wildcard refspec prefixes.
  if (![base, remote, branch].every((word) => /^[a-zA-Z0-9_][a-zA-Z0-9._/-]*$/.test(word)))
    return null
  return behind ? `git fetch ${remote} ${branch}:${base}` : `git push ${remote} ${base}:${branch}`
}

export function draftSyncSummary(
  locale: DesktopLocale,
  { base, planned, upstream, ahead, behind }: Divergence,
) {
  const summary = [
    behind &&
      desktopText(locale, behind === 1 ? 'sync.behind_one' : 'sync.behind_many', {
        count: behind,
        upstream,
      }),
    ahead &&
      desktopText(locale, ahead === 1 ? 'sync.ahead_one' : 'sync.ahead_many', { count: ahead }),
  ]
    .filter(Boolean)
    .join(' · ')
  return planned ? desktopText(locale, 'sync.on_base', { base, summary }) : summary
}

export function watchDraftSync(
  target: DraftTarget,
  taskId: string,
  autoFetch: boolean,
  publish: (value: Divergence | null | 'refreshing') => void,
) {
  const { client, cwd } = target
  let revision = 0
  let shown: Divergence | null = null
  let stopped = false
  async function refresh() {
    const version = ++revision
    const current = () => !stopped && version === revision && client.connected
    if (shown) publish('refreshing')
    let fetching: Promise<void> | undefined
    const next = await readDraftSync(target, (base) => {
      if (autoFetch && current()) fetching = refreshUpstream(client, cwd, base)
    }).catch(() => null)
    if (!current()) return
    if (fetching) {
      if (next || shown) publish('refreshing')
      await fetching
      // A successful fetch invalidates the checkout and starts a newer read.
      if (!current()) return
    }
    shown = next
    publish(next)
  }
  const unsubscribe = subscribeWorkspaceInvalidation(client, taskId, refresh, cwd)
  const disconnect = client.subscribeConnectionState((state) => {
    if (state === 'connected') void refresh()
    else {
      revision++
      shown = null
      publish(null)
    }
  })
  return {
    async confirm(expected: Divergence) {
      if (stopped || shown !== expected || !client.connected) return false
      const version = revision
      const next = await readDraftSync(target).catch(() => null)
      if (stopped || version !== revision || !client.connected) return false
      shown = next
      publish(next)
      return (
        !!next &&
        next.head === expected.head &&
        next.base === expected.base &&
        next.upstream === expected.upstream &&
        next.ahead === expected.ahead &&
        next.behind === expected.behind
      )
    },
    stop() {
      stopped = true
      unsubscribe()
      disconnect()
    },
  }
}

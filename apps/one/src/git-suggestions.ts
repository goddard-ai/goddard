import type { BranchSnapshot, WakuClient } from '@waku/client'
import { proxy } from 'onyxia/valtio'
import type { PaletteGit } from './palette-git'
import { pendingGitOperation } from './git-operation'

type Checkout = {
  cwd: string
  branch: string | null
  detachedHead: string | null
  additions: number
  deletions: number
  remoteDefault: string | null
  canPull: boolean
  revision: number
}
const empty = proxy<Record<string, Checkout | undefined>>({})
const checkouts = new WeakMap<WakuClient, typeof empty>()
let revision = 0
export function checkoutSignals(client: WakuClient | null) {
  if (!client) return empty
  let values = checkouts.get(client)
  if (!values) {
    values = proxy<Record<string, Checkout | undefined>>({})
    checkouts.set(client, values)
  }
  return values
}

// Share the toolbar's daemon read. Never infer a clean pull from the behind count.
export function checkoutPublisher(client: WakuClient, taskId: string, cwd: string) {
  const values = checkoutSignals(client)
  let last: Checkout | undefined
  function clear() {
    if (values[taskId] === last) delete values[taskId]
    last = undefined
  }
  function publish(snapshot: BranchSnapshot | null) {
    if (!snapshot) {
      clear()
      return
    }
    values[taskId] = {
      cwd,
      branch: snapshot.current,
      detachedHead: snapshot.detached_head,
      additions: snapshot.additions,
      deletions: snapshot.deletions,
      remoteDefault: snapshot.remote_default,
      canPull: snapshot.can_pull === true,
      revision: ++revision,
    }
    last = values[taskId]
  }
  return { clear, publish }
}

// Seed the dialog while InspectCommit is in flight. Toolbar counts describe
// all changes and carry no authority to enable generation, commit or push.
export function cachedCommitSummary(client: WakuClient, taskId: string | undefined, cwd: string) {
  const cached = taskId && client.connected ? checkouts.get(client)?.[taskId] : undefined
  const match = cached?.cwd === cwd ? cached : undefined
  return {
    branch: match?.branch ?? match?.detachedHead ?? 'HEAD',
    additions: match?.additions ?? 0,
    deletions: match?.deletions ?? 0,
    staged_additions: 0,
    staged_deletions: 0,
  }
}

export type GitSuggestion = 'commit' | 'push' | 'sync'
export function suggestedGitAction(
  checkout: Checkout | undefined,
  disabled: readonly string[],
  pick?: string,
): GitSuggestion | undefined {
  if (!checkout) return
  if (checkout.branch && checkout.canPull && !disabled.includes('sync')) return 'sync'
  if ((pick === 'commit' || (pick === 'push' && checkout.branch)) && !disabled.includes(pick))
    return pick
}
export type GitOffer = {
  client: WakuClient
  taskId: string
  checkout: string
  revision: number
  action: GitSuggestion
}
export function acceptGitOffer(
  offer: GitOffer,
  git: PaletteGit | null,
  open: (context: NonNullable<PaletteGit['commit']>) => void,
) {
  const { client, taskId, checkout, action, revision } = offer
  const branch = checkoutSignals(client)[taskId]
  const context = git?.commit
  if (
    !branch ||
    branch.revision !== revision ||
    branch.cwd !== git?.cwd ||
    !context ||
    context.task?.id !== taskId ||
    context.checkout !== checkout ||
    git.client !== client ||
    !client.connected ||
    !context.current() ||
    context.pendingCommit !== null ||
    !context.available() ||
    pendingGitOperation(checkout)
  )
    return false
  if (action === 'commit') open(context)
  else {
    if (!branch.branch || (action === 'sync' && !branch.canPull)) return false
    void git.run(action === 'sync' ? 'pull' : 'push', branch.branch)
  }
  return true
}

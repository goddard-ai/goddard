import { observedLanding } from '@waku/client'
import { pendingLandingConflict } from './git-landing-recovery'
import { retireWorkspace } from './workspace-use'
import type {
  AgentSession,
  BranchEntry,
  BranchMetadata,
  SessionWorkspace,
  WakuClient,
} from '@waku/client'
import { picksWorktreeBase } from './git-base'
import { beginGitOperation, gitPanelFor, watchGitCheckout } from './git-operation'
import { invalidateCheckout } from './workspace-invalidation'

export type BranchChoice = {
  kind: 'branch'
  name: string
  mode: 'checkout' | 'create' | 'reset' | 'plan'
}

export function branchBusy(status: AgentSession['status']) {
  return ['connecting', 'working', 'waiting', 'background'].includes(status)
}

export function branchSelection(task: AgentSession, snapshot: BranchMetadata, detached = 'Detached HEAD') {
  const workspace = task.workspace
  const planned = workspace?.kind === 'newWorktree'
  const reset = picksWorktreeBase(task)
  const base =
    workspace?.kind === 'worktree' || planned
      ? (workspace.baseBranch ?? snapshot.default_branch)
      : snapshot.default_branch
  const head = snapshot.current ?? snapshot.detached_head
  const selected =
    (planned
      ? (base ?? head)
      : reset
        ? (snapshot.current ?? base ?? snapshot.detached_head)
        : workspace?.kind === 'worktree'
          ? (snapshot.current ?? workspace.branch ?? snapshot.detached_head)
          : head) ?? detached
  return {
    mode: planned ? ('plan' as const) : reset ? ('reset' as const) : ('checkout' as const),
    selected,
    label: !snapshot.current && base && base !== selected ? selected + ' (' + base + ')' : selected,
  }
}

// A missing snapshot may still be loading. Only a confirmed non-repository hides the label.
export function employeeBranchLabel(
  task: AgentSession,
  snapshot: BranchMetadata | null | undefined,
  detached: string,
) {
  if (snapshot === null) return null
  if (snapshot) return branchSelection(task, snapshot, detached).label
  const workspace = task.workspace
  if (workspace?.kind === 'worktree') return workspace.branch ?? workspace.baseBranch ?? detached
  if (workspace?.kind === 'newWorktree') return workspace.baseBranch ?? detached
  return detached
}

export function branchRows(
  entries: readonly BranchEntry[],
  selected: string,
  search: string,
  now: number,
) {
  const query = search.trim().toLowerCase()
  const tokens = query ? query.split(/\s+/) : []
  const ranked = entries.flatMap((entry) => {
    const name = entry.name.toLowerCase()
    let fit = 0
    for (const token of tokens) {
      const at = name.indexOf(token)
      if (at < 0) return []
      fit += 1 - at / name.length
    }
    const recency =
      entry.last_commit_at == null
        ? 0
        : 2 ** (-Math.max(0, now - entry.last_commit_at) / (30 * 86400))
    return [
      {
        entry,
        exact: name === query,
        selected: entry.name === selected,
        score: (0.7 * fit) / Math.max(1, tokens.length) + 0.3 * recency,
      },
    ]
  })
  ranked.sort(
    (a, b) =>
      Number(b.exact) - Number(a.exact) ||
      Number(b.selected) - Number(a.selected) ||
      b.score - a.score ||
      (a.entry.name < b.entry.name ? -1 : a.entry.name > b.entry.name ? 1 : 0),
  )
  return ranked.map((item) => item.entry)
}

export function selectableBranches(rows: BranchEntry[], mode: BranchChoice['mode']) {
  return mode === 'checkout' ? rows.filter((row) => !row.checked_out_elsewhere) : rows
}

export function nextBranchIndex(highlight: number | null, step: number, count: number) {
  if (!count) return null
  return ((highlight ?? (step > 0 ? -1 : 0)) + step + count) % count
}

export async function inspectBranches(client: WakuClient, cwd: string) {
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'inspectBranches', cwd },
  })
  if (response.type !== 'workspace' || response.result.type !== 'branches')
    throw new Error('Could not load branches.')
  return response.result.snapshot
}

export async function applyBranchChoice(
  client: WakuClient,
  task: AgentSession,
  cwd: string,
  choice: BranchChoice,
  draft: boolean,
  active: () => boolean,
): Promise<SessionWorkspace> {
  let workspace: SessionWorkspace | undefined
  const reserved = await retireWorkspace([task.id], async () => {
    workspace = await changeBranch(client, task, cwd, choice, draft, active)
  })
  if (!reserved || !workspace) throw new Error('Another operation is using this workspace.')
  return workspace
}

async function changeBranch(
  client: WakuClient,
  task: AgentSession,
  cwd: string,
  choice: BranchChoice,
  draft: boolean,
  active: () => boolean,
): Promise<SessionWorkspace> {
  const branch = choice.name.trim()
  const reset = choice.mode === 'reset'
  const create = choice.mode === 'create'
  if (
    !branch ||
    !active() ||
    !client.connected ||
    branchBusy(task.status) ||
    task.archived_at != null
  )
    throw new Error('The task changed or is running. Refresh and try again.')
  if (choice.mode === 'plan') {
    if (!draft || task.workspace?.kind !== 'newWorktree')
      throw new Error('The draft workspace changed.')
    return { kind: 'newWorktree', baseBranch: branch }
  }
  const state = await client.request({ type: 'loadTaskState' })
  if (state.type !== 'taskState') throw new Error('Could not load task state.')
  const saved = state.sessions.find((item) => item.id === task.id)
  const current = draft ? task : saved
  if (
    !current ||
    (draft && saved) ||
    current.project_id !== task.project_id ||
    current.metadata_revision !== task.metadata_revision ||
    branchBusy(current.status) ||
    current.archived_at != null
  )
    throw new Error('The task changed or is running. Refresh and try again.')
  const workspace = current.workspace ?? { kind: 'local' as const }
  if (workspace.kind === 'newWorktree' || task.workspace?.kind === 'newWorktree')
    throw new Error('The task workspace changed. Refresh and try again.')
  if (
    workspace.kind === 'worktree'
      ? workspace.path !== cwd ||
        !!workspace.adoptedBy ||
        task.workspace?.kind !== 'worktree' ||
        task.workspace.path !== cwd ||
        !!workspace.borrowed !== !!task.workspace.borrowed ||
        (reset
          ? !picksWorktreeBase(current) || !picksWorktreeBase(task)
          : !create && picksWorktreeBase(current))
      : reset ||
        task.workspace?.kind === 'worktree' ||
        state.projects.find((item) => item.id === current.project_id)?.path !== cwd
  )
    throw new Error('The task workspace changed. Refresh and try again.')
  if (
    reset &&
    state.sessions.some(
      (row) =>
        row.id !== task.id &&
        row.workspace?.kind === 'worktree' &&
        !row.workspace.adoptedBy &&
        row.workspace.path === cwd,
    )
  )
    throw new Error('Another task also uses this worktree. Its base cannot be reset.')
  if (!active() || !client.connected) throw new Error('The task connection changed.')
  let changed = false
  try {
    const response = await client.request({
      type: 'workspace',
      operation: reset
        ? { type: 'resetWorktree', path: cwd, base_ref: branch }
        : { type: 'checkoutBranch', cwd, branch, create },
    })
    if (response.type !== 'workspace' || response.result.type !== 'branchChanged')
      throw new Error('Could not confirm the branch change.')
    changed = true
    if (workspace.kind === 'local') return workspace
    const next = reset
      ? { ...workspace, branch: null, baseBranch: branch }
      : { ...workspace, branch: response.result.snapshot.current }
    if (draft) return next
    const previous = {
      type: 'workspace' as const,
      workspace,
      moved_from: current.workspace_moved_from ?? null,
    }
    const result = await client.request({
      type: 'applySidebarIntent',
      intent: {
        client_id: crypto.randomUUID(),
        generation: 1,
        operation_id: crypto.randomUUID(),
        expected_revision: current.metadata_revision ?? 0,
        expected: { type: 'task', id: current.id, edit: previous },
        edit: { type: 'task', id: current.id, edit: { ...previous, workspace: next } },
      },
    })
    const updated =
      result.type === 'sidebarIntent' && result.result.type === 'task'
        ? result.result.session
        : null
    if (
      updated?.id !== task.id ||
      updated.workspace?.kind !== 'worktree' ||
      updated.workspace.path !== cwd ||
      updated.workspace.adoptedBy ||
      !!updated.workspace.borrowed !== !!next.borrowed ||
      (updated.workspace.baseBranch ?? null) !== (next.baseBranch ?? null) ||
      (updated.workspace.branch ?? null) !== (next.branch ?? null)
    )
      throw new Error('The task metadata was not updated.')
    return next
  } catch (cause) {
    throw new Error(
      (changed
        ? 'Branch changed, but task metadata may be out of date. '
        : 'The checkout may have changed. Check its current branch before retrying. ') +
        (cause instanceof Error ? cause.message : 'Could not change branches.'),
    )
  }
}

export async function changeComposerBranch(
  client: WakuClient,
  task: AgentSession,
  path: string,
  daemon: string,
  choice: BranchChoice,
  draft: boolean,
  current: () => boolean,
  remoteScope?: string,
  journals?: Pick<Storage, 'getItem'>,
) {
  const cwd = task.workspace?.kind === 'worktree' ? task.workspace.path : path
  if (choice.mode === 'plan') return applyBranchChoice(client, task, cwd, choice, draft, current)
  const storage = journals ?? localStorage
  const checkout = JSON.stringify([daemon, cwd])
  const panel = gitPanelFor(checkout)
  const clear = () => checkoutJournalsClear(client, task.id, cwd, daemon, storage, remoteScope)
  const finish = (!panel || panel.available()) && clear() && beginGitOperation(checkout)
  if (!finish) throw new Error('Another Git operation needs attention.')
  let visit: ReturnType<typeof watchGitCheckout> | undefined
  try {
    visit = watchGitCheckout(client, () => current() && clear())
    panel?.changing(true)
    return await applyBranchChoice(client, task, cwd, choice, draft, visit.current)
  } finally {
    visit?.stop()
    finish()
    panel?.changing(false)
    invalidateCheckout(client, cwd, task.id)
  }
}

export function checkoutJournalsClear(
  client: WakuClient,
  taskId: string,
  cwd: string,
  daemon: string,
  storage: Pick<Storage, 'getItem'>,
  remoteScope?: string,
) {
  const checkout = JSON.stringify([daemon, cwd])
  const landing = observedLanding(client, taskId, cwd)
  return (
    (!landing ||
      (landing.phase === 'known' && (!landing.job || landing.job.state === 'finished'))) &&
    !pendingLandingConflict(storage, landing, daemon, cwd, taskId, remoteScope, client) &&
    ['pending-sync', 'pending-commit', 'legacy-landing'].every(
      (key) => storage.getItem('goddard.one.' + key + ':' + checkout) === null,
    )
  )
}

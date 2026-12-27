import { observedLanding } from '@waku/client'
import { checkLandingQueue, pendingLandingConflict } from './git-landing-recovery'
import { landTask } from './landing-command'
import { pushReviewedBranch } from './git-push'
import type { AgentSession, WakuClient } from '@waku/client'
import { eligibleWorktree, baseChoices } from './git-base'
import { beginGitOperation, pendingGitOperation, gitPanelFor, watchGitCheckout } from './git-operation'
import { runGitSync, syncDetails, replaceSyncRecord } from './git-sync'

export type PaletteGit = NonNullable<ReturnType<typeof paletteGit>>

/** A dialog must not persist a commit message under an obsolete privacy state. */
export function sameGitTaskPrivacy(
  initial: Pick<AgentSession, 'id' | 'incognito'> | null | undefined,
  current: Pick<AgentSession, 'id' | 'incognito'> | null | undefined,
) {
  return (
    !!initial &&
    !!current &&
    initial.id === current.id &&
    Boolean(initial.incognito) === Boolean(current.incognito)
  )
}

/** Capture the task-owned checkout without retaining a mutable task object. */
export function paletteTaskCheckout(
  task: AgentSession | null | undefined,
  projectPath: string | null,
) {
  if (!task || task.archived_at != null || task.workspace?.kind === 'newWorktree') return null
  const workspace = eligibleWorktree(task, true)
  const cwd = task.workspace?.kind === 'worktree' ? workspace?.path : projectPath
  if (!cwd) return null
  return JSON.stringify([
    task.id,
    task.project_id,
    task.workspace?.kind ?? null,
    projectPath,
    cwd,
    workspace?.baseBranch ?? null,
    Boolean(task.incognito),
  ])
}

export function paletteGit(
  task: AgentSession | null,
  client: WakuClient | null,
  daemon: string,
  projectPath: string | null,
  current: () => boolean,
  notify: (message: string) => void,
  refresh: (conflict: boolean, landing?: boolean) => void,
  restoreFocus: () => void,
  remoteOwner?: string | null,
) {
  if (!client?.connected || task?.archived_at != null || task?.workspace?.kind === 'newWorktree')
    return null
  const workspace = task && eligibleWorktree(task, true)
  const cwd = task?.workspace?.kind === 'worktree' ? workspace?.path : projectPath
  if (!cwd) return null
  const base = workspace?.baseBranch ?? null
  const canChange = !!task && !!eligibleWorktree(task)
  const checkout = JSON.stringify([daemon, cwd])
  const key = 'goddard.one.pending-sync:' + checkout
  const commitKey = 'goddard.one.pending-commit:' + checkout
  const readLanding = () => task && workspace
    ? pendingLandingConflict(localStorage, observedLanding(client, task.id, cwd),
        daemon, cwd, task.id, remoteOwner ?? undefined, client)
    : null
  let landing: ReturnType<typeof readLanding> = null
  let pendingCommit: string | null = null
  let recovery: string | null = null
  try {
    const saved = localStorage.getItem(key)
    if (saved === null && !pendingGitOperation(checkout) && !gitPanelFor(checkout) &&
        localStorage.getItem(commitKey) === null)
      landing = readLanding()
    if (syncDetails(saved)?.picker) {
      recovery = saved
    } else if (!task) {
      recovery = saved
      pendingCommit = localStorage.getItem(commitKey)
    }
    // A task owns base-change recovery. Never dismiss it from an unrelated terminal.
    if (syncDetails(recovery)?.destination) return null
  } catch {
    return null
  }
  const stoppedPicker = !!syncDetails(recovery)?.picker
  function available() {
    try {
      return (
        !pendingGitOperation(checkout) &&
        (gitPanelFor(checkout)?.available() ?? true) &&
        localStorage.getItem(key) === recovery &&
        localStorage.getItem(commitKey) === pendingCommit &&
        localStorage.getItem('goddard.one.legacy-landing:' + checkout) === null
      )
    } catch {
      return false
    }
  }
  const recovering = stoppedPicker || !!landing
  if (!recovering && !available()) return null
  async function reviewLanding(resolved: boolean) {
    if (!landing || !cwd || !current() || !client?.connected || pendingGitOperation(checkout)) return
    try {
      if (landing.kind === 'queued') await checkLandingQueue(client, landing.job, cwd)
      if (!current() || !client.connected || pendingGitOperation(checkout)) return
      if (localStorage.getItem(key) !== null || localStorage.getItem(commitKey) !== null ||
          gitPanelFor(checkout)) return notify('Another Git operation needs attention.')
      const latest = readLanding()
      if (!latest || latest.key !== landing.key ||
          (landing.kind === 'legacy' && (latest.kind !== 'legacy' || latest.record !== landing.record)))
        return notify('The selected landing changed.')
      if (!resolved) return refresh(true, true)
      if (landing.kind === 'queued') localStorage.setItem(landing.key, 'resolved')
      else localStorage.removeItem(landing.key)
      refresh(false)
    } catch (cause) {
      notify(cause instanceof Error ? cause.message : 'Could not review the landing.')
    }
  }
  async function execute(
    action: GitAction | RecoveryAction | 'land' | { destination: string; reviewedBranch?: string },
  ) {
    if (pendingCommit !== null || !current() || !client?.connected || !cwd) return
    const finish = available() && beginGitOperation(checkout)
    if (!finish) return notify('Another Git operation needs attention.')
    const visit = watchGitCheckout(client, current)
    const panel = gitPanelFor(checkout)
    panel?.changing(true)
    if (typeof action !== 'string') notify('Rebasing onto ' + action.destination + '…')
    if (action === 'pull') notify('Pulling changes…')
    try {
      if (action === 'land') {
        if (!task || !workspace) return
        const conflict = await landTask(
          client,
          task,
          daemon,
          localStorage,
          visit.current,
          () => {
            if (current()) refresh(false)
          },
          (detail) => {
            if (current()) notify(detail)
          },
        )
        if (current()) refresh(conflict, true)
        return
      }
      if (typeof action === 'string') {
        let result: string | null
        if (action === 'abort' || action === 'merge' || action === 'resolved') {
          if (!recovery) return
          if (action === 'resolved') {
            replaceSyncRecord(localStorage, key, recovery, null)
            result = 'Sync notice dismissed.'
          } else {
            result = await runGitSync(
              client,
              cwd,
              null,
              { kind: action, record: recovery },
              localStorage,
              key,
              visit.current,
            )
          }
        } else {
          if (recovery) return
          result = await runPaletteGit(client, cwd, base, action, localStorage, key, visit.current)
        }
        if (current()) {
          notify(
            result ??
              (task
                ? 'Conflict during rebase'
                : 'Git conflict. Reopen the command palette for recovery options.'),
          )
          refresh(!result)
        }
        return
      }
      if (!task) return
      const { destination, reviewedBranch } = action
      let branch = reviewedBranch
      if (!branch) {
        const identity = await client.request({
          type: 'workspace',
          operation: { type: 'inspectBranchMetadata', cwd, identity_only: true },
        })
        if (
          identity.type !== 'workspace' ||
          identity.result.type !== 'branchMetadata' ||
          !identity.result.snapshot?.current
        )
          throw new Error('Check out a branch before rebasing.')
        branch = identity.result.snapshot.current
      }
      const result = await runGitSync(
        client,
        cwd,
        base,
        { kind: 'base', target: { branch, destination, original: base, taskId: task.id } },
        localStorage,
        key,
        visit.current,
      )
      if (current()) {
        if (result) notify(result)
        else notify('Conflict rebasing onto ' + destination)
        refresh(!result)
      }
    } catch (error) {
      if (current()) {
        notify(error instanceof Error ? error.message : 'Could not complete the Git operation.')
        refresh(action === 'land' || localStorage.getItem(key) !== null)
      }
    } finally {
      visit.stop()
      finish()
      panel?.changing(false)
    }
  }
  return {
    syncScope: { client, daemon, cwd, current, remoteOwner },
    base: recovering ? null : base,
    client,
    canChange: !recovering && canChange,
    cwd,
    commit:
      !recovering && recovery === null
        ? {
            client,
            cwd,
            task,
            base,
            checkout,
            current,
            notify,
            refresh,
            available,
            pendingCommit,
            restoreFocus,
          }
        : null,
    land:
      !stoppedPicker && task && workspace
        ? {
            client, taskId: task.id, cwd, base, current,
            run: () => landing ? reviewLanding(false) : execute('land'),
          }
        : null,
    acknowledgeLanding: landing ? () => reviewLanding(true) : null,
    commands: !recovering && pendingCommit === null ? paletteGitEntries(recovery) : [],
    run: (action: GitAction | RecoveryAction) => execute(action),
    id: JSON.stringify([checkout, task?.id, base]),
    load: () => baseChoices(client, cwd, base),
    rebaseCurrent: () => (base ? execute({ destination: base }) : undefined),
    choose(branch: string, destination: string) {
      if (!current() || !canChange) return
      if (destination === base) return notify('Already based on ' + base)
      return execute({ destination, reviewedBranch: branch })
    },
  }
}

type GitAction = 'push' | 'pull' | 'pull-rebase'
const gitCommands = [
  ['push', 'Git: Push', 'git push publish upstream remote'],
  ['pull', 'Git: Pull', 'git pull fetch fast forward upstream remote'],
  ['pull-rebase', 'Git: Pull with Rebase', 'git pull fetch rebase sync upstream remote'],
] as const

export async function runPaletteGit(
  client: WakuClient,
  cwd: string,
  base: string | null,
  action: GitAction,
  storage: Storage,
  key: string,
  current: () => boolean,
) {
  const active = () => client.connected && current() && storage.getItem(key) === null
  if (!active()) throw new Error('The selected checkout or pending sync changed.')
  if (action === 'pull') {
    // The daemon checks cleanliness and divergence when handling the fast-forward request.
    const response = await client.request({
      type: 'workspace',
      operation: { type: 'pullUpstream', cwd, strategy: 'merge', fast_forward_only: true },
    })
    if (
      response.type !== 'workspace' ||
      response.result.type !== 'pull' ||
      response.result.outcome !== 'clean'
    )
      throw new Error('Could not confirm the fast-forward pull. Check the checkout.')
    return 'Changes pulled'
  }
  const response = await client.request({
    type: 'workspace',
    operation: { type: 'inspectGitPanel', cwd, base },
  })
  const snapshot =
    response.type === 'workspace' && response.result.type === 'gitPanel'
      ? response.result.snapshot
      : null
  if (!snapshot || !active()) throw new Error('Could not confirm the selected checkout.')
  if (action === 'push') {
    await pushReviewedBranch(client, cwd, base, snapshot, active)
    return 'Push completed.'
  }
  if (!snapshot.upstream) throw new Error('This branch has no upstream.')
  return runGitSync(client, cwd, base, { kind: 'sync', reviewed: snapshot }, storage, key, current)
}

type RecoveryAction = 'abort' | 'merge' | 'resolved'
export function paletteGitEntries(
  recovery: string | null,
): readonly (readonly [GitAction | RecoveryAction, string, string])[] {
  if (recovery === null) return gitCommands
  const details = syncDetails(recovery)
  if (details?.destination) return []
  const rows: [RecoveryAction, string, string][] = []
  if (details?.canMerge)
    rows.push(['merge', 'Merge instead', 'git pull rebase conflict merge instead'])
  if (details?.detail)
    rows.push(['abort', 'Abort sync', 'git pull rebase merge conflict abort sync'])
  rows.push(['resolved', 'I resolved the sync', 'git conflict resolved dismiss sync'])
  return rows
}

export function ambientGitCheckout(
  terminalId: string | null,
  activePane: string | null,
  terminals: readonly {
    id: string
    cwd: string
    exited: boolean
    shell: { workingDirectory: string }
  }[],
  project?: { id: string; path: string },
) {
  if (terminalId) {
    const terminal = terminals.find((item) => item.id === (activePane ?? terminalId))
    if (!terminal || terminal.exited) return null
    const cwd = terminal.shell.workingDirectory || terminal.cwd
    return cwd
      ? { cwd, pane: terminal.id, scope: JSON.stringify(['terminal', terminal.id, cwd]) }
      : null
  }
  return project?.path
    ? {
        cwd: project.path,
        pane: null,
        scope: JSON.stringify(['project', project.id, project.path]),
      }
    : null
}

import { recordOperation } from './action-journal'
import { desktopText, type DesktopLocale } from './desktop-language'
import { inspectBranches } from './branch-choice'
import { invalidateCheckout } from './workspace-invalidation'
import type { LandingFollowUp } from './landing-follow-up'
import type { LandingOwner } from './auto-resolve-landing'
import type { AutomaticConflict } from './auto-resolve-sync'
import { pickerConflict, type SyncResolution } from './palette-sync'
import { BasePushFailure } from './landed-push-action'
import { pushWorkspaceBranch } from './workspace-push'
import type { GitRecoveryPanel } from './task-panel'
import { observedLanding } from '@waku/client'
import { checkLandingQueue, pendingLandingConflict } from './git-landing-recovery'
import { landTask } from './landing-command'
import { readCommitHead, readPendingCommit } from './git-commit-journal'
import { pushReviewedBranch } from './git-push'
import type { AgentSession, WakuClient } from '@waku/client'
import { eligibleWorktree, baseChoices } from './git-base'
import { beginGitOperation, pendingGitOperation, gitPanelFor, watchGitCheckout } from './git-operation'
import { runGitSync, syncDetails, replaceSyncRecord } from './git-sync'

export type PaletteGit = NonNullable<ReturnType<typeof paletteGit>>

// Commit and sync follow the focused terminal checkout. Landing and
// rewriting a task base must always use the composer's worktree owner.
export function paletteGitTargets(
  hasTask: boolean,
  dockedShell: boolean,
  commands: (fromComposer: boolean) => PaletteGit | null,
) {
  const git = commands(false)
  const worktreeGit = hasTask ? (dockedShell ? commands(true) : git) : null
  return { git, worktreeGit }
}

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
    workspace?.branch ?? null,
    Boolean(workspace?.borrowed),
    workspace?.baseBranch ?? null,
    Boolean(task.incognito),
  ])
}

// A linked-task metadata update can arrive while the remaining tasks are
// still being saved. Only the destination of this exact rebase may differ.
export function captureTaskCheckout(task: AgentSession | null, path: string | null) {
  const checkout = paletteTaskCheckout(task, path)
  const original = task?.workspace?.kind === 'worktree' ? task.workspace.baseBranch : undefined
  const matches = (live: AgentSession | undefined, project: string | null, destination?: string) => {
    if (!checkout || !live) return false
    const workspace = live.workspace
    if (destination && workspace?.kind === 'worktree' && workspace.baseBranch === destination)
      return checkout === paletteTaskCheckout({ ...live, workspace: { ...workspace, baseBranch: original } }, project)
    return checkout === paletteTaskCheckout(live, project)
  }
  return { key: checkout, matches }
}

export function paletteGit(
  task: AgentSession | null,
  client: WakuClient | null,
  daemon: string,
  projectPath: string | null,
  current: (expectedBase?: string) => boolean,
  notify: (message: string) => void,
  refresh: (openGit: boolean, recovery?: GitRecoveryPanel) => void,
  restoreFocus: () => void,
  remoteOwner?: string | null,
  autoResolve?: (conflict: SyncResolution) => void,
  autoWorktree?: (conflict: AutomaticConflict) => void,
  remind?: (owner: LandingOwner) => void,
  locale: DesktopLocale = 'en',
  verifyRoot?: () => Promise<boolean>,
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
    pendingCommit = localStorage.getItem(commitKey)
    if (saved === null && pendingCommit === null && !pendingGitOperation(checkout) &&
        !gitPanelFor(checkout))
      landing = readLanding()
    const details = syncDetails(saved)
    // The same checkout can be shared by several tasks or an ambient terminal.
    if (details?.baseTaskId !== undefined && details.baseTaskId !== task?.id) return null
    recovery = saved
  } catch {
    return null
  }
  const stoppedPicker = !!syncDetails(recovery)?.picker
  function available(expectedCommit = pendingCommit) {
    try {
      return (
        !pendingGitOperation(checkout) &&
        (gitPanelFor(checkout)?.available() ?? true) &&
        localStorage.getItem(key) === recovery &&
        localStorage.getItem(commitKey) === expectedCommit &&
        localStorage.getItem('goddard.one.legacy-landing:' + checkout) === null
      )
    } catch {
      return false
    }
  }
  const recovering = recovery !== null || !!landing || pendingCommit !== null
  const commands = !stoppedPicker && !landing && pendingCommit === null
    ? paletteGitEntries(recovery, task?.id)
    : []
  if (!stoppedPicker && !landing && !available()) return null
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
      if (!resolved) return refresh(true, 'landing')
      if (landing.kind === 'queued') localStorage.setItem(landing.key, 'resolved')
      else localStorage.removeItem(landing.key)
      refresh(false)
    } catch (cause) {
      notify(cause instanceof Error ? cause.message : 'Could not review the landing.')
    }
  }
  async function execute(
    action: GitAction | RecoveryAction | 'land' | { destination: string; reviewedBranch?: string } | 'push-base',
    ready: () => boolean = () => true,
    failed?: (failure: BasePushFailure) => void,
    expected?: LandingFollowUp,
    expectedBranch?: string,
  ) {
    if (pendingCommit !== null || !current() || !client?.connected || !cwd) return
    if (recovering && !commands.some(([kind]) => kind === action)) return
    if (action === 'review') {
      if (!task || !recovery || !available()) return notify('The selected sync conflict changed.')
      refresh(true, 'sync')
      return
    }
    const finish = available() && beginGitOperation(checkout)
    if (!finish) return notify('Another Git operation needs attention.')
    let reminder: LandingOwner | undefined
    let stopped: AutomaticConflict | null = null
    const visit = watchGitCheckout(client, () =>
      current() && ready() && readPendingCommit(commitKey) === null,
    )
    const panel = gitPanelFor(checkout)
    panel?.changing(true)
    if (typeof action !== 'string')
      notify(desktopText(locale, 'git_panel.rebasing_onto', { base: action.destination }))
    if (action === 'pull') notify(desktopText(locale, 'git_panel.pulling'))
    try {
      if (verifyRoot && (!(await verifyRoot()) || !visit.current()))
        return notify('The terminal checkout changed. Reopen the command palette.')
      if (action === 'push-base') {
        if (!task) return
        const message = await pushWorkspaceBranch(client, task, cwd, visit.current, expected, locale, {
          storage: localStorage, origin: checkout,
        })
        if (message) recordOperation(client, task, 'sync-base')
        if (message && current()) {
          notify(message)
          refresh(false)
        }
        return
      }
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
          (attempt) => {
            if (!autoWorktree || !visit.current()) return
            stopped = {
              scope: { client, daemon, cwd, current, remoteOwner }, target: { cwd },
              landingTaskId: task.id, historyGeneration: task.history_generation ?? 0,
              incognito: !!task.incognito, attempt,
            }
          },
          () => {
            if (!remind || !visit.current()) return
            reminder = {
              scope: { client, daemon, cwd, current, remoteOwner },
              landingTaskId: task.id, historyGeneration: task.history_generation ?? 0,
              incognito: !!task.incognito,
            }
          },
          locale,
        )
        if (current() && !stopped) refresh(conflict, 'landing')
        return
      }
      if (typeof action === 'string') {
        let result: string | null
        if (action === 'abort' || action === 'merge' || action === 'resolved' || action === 'save') {
          if (!recovery) return
          if (action === 'resolved') {
            replaceSyncRecord(localStorage, key, recovery, null)
            result = 'Sync notice dismissed.'
          } else {
            result = await runGitSync(
              client,
              cwd,
              base,
              { kind: action, record: recovery },
              localStorage,
              key,
              visit.current,
              { locale, verifyRoot },
            )
          }
        } else {
          if (recovery) return
          result = await runPaletteGit(client, cwd, base, action, localStorage, key,
            visit.current, autoResolve ? cwd : undefined, expectedBranch, locale, verifyRoot)
          recordOperation(client, task, action === 'push' ? 'push' : 'sync')
          if (result === null && autoResolve && visit.current()) {
            stopped = pickerConflict({ client, daemon, cwd, current, remoteOwner, verifyRoot }, cwd, localStorage)
            if (stopped) return
          }
        }
        if (current()) {
          notify(
            result ??
              (task
                ? desktopText(locale, action === 'merge' ? 'git_panel.merge_conflict' : 'git_panel.rebase_conflict')
                : 'Git conflict. Reopen the command palette for recovery options.'),
          )
          refresh(!result, 'sync')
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
        { locale, verifyRoot },
      )
      recordOperation(client, task, 'rebase')
      if (result === null && (autoWorktree || autoResolve) && visit.current()) {
        const record = localStorage.getItem(key)
        const details = syncDetails(record)
        if (record && details?.baseTaskId === task.id && details.destination === destination &&
            details.conflict && !details.resolvingBase) {
          let expectedBase: string | undefined
          stopped = {
            scope: { client, daemon, cwd, remoteOwner, current: () => current(expectedBase) },
            checkout, record, target: { cwd }, baseTaskId: task.id, destination,
            acceptBase: (next) => { if (next === destination) expectedBase = next },
          }
          return
        }
      }
      if (current()) {
        if (result) notify(result)
        else notify(desktopText(locale, 'git_panel.rebase_onto_conflict_description', { base: destination }))
        refresh(!result, 'sync')
      }
    } catch (error) {
      if (error instanceof BasePushFailure && failed && visit.current()) return failed(error)
      if (current()) {
        notify(error instanceof Error ? error.message : 'Could not complete the Git operation.')
        let needsReview = true
        try {
          needsReview = action === 'land' || localStorage.getItem(commitKey) !== null ||
            localStorage.getItem(key) !== null
        } catch {
          // Unavailable recovery storage cannot establish a clean checkout.
        }
        refresh(needsReview)
      }
    } finally {
      visit.stop()
      finish()
      panel?.changing(false)
      if (action !== 'resolved') invalidateCheckout(client, cwd, task?.id)
      if (reminder) remind?.(reminder)
      if (stopped) {
        if ('landingTaskId' in stopped) autoWorktree?.(stopped)
        else if ('baseTaskId' in stopped) (autoWorktree ?? autoResolve)?.(stopped)
        else autoResolve?.(stopped)
      }
    }
  }
  return {
    checkout,
    syncScope: { client, daemon, cwd, current, remoteOwner, verifyRoot },
    base: recovering ? null : base,
    client,
    canChange: !recovering && canChange,
    cwd,
    commit:
      !landing && recovery === null
        ? {
            client,
            cwd,
            task,
            base,
            checkout,
            current,
            verifyRoot,
            notify,
            refresh,
            // Recovery may have opened this dialog with a pending receipt.
            // Only a clean journal permits a new action after acknowledgement.
            available: () => available(null),
            pendingCommit,
            restoreFocus,
          }
        : null,
    land:
      pendingCommit === null && !recovery && task && workspace
        ? {
            client, taskId: task.id, cwd, base, current,
            run: () => landing ? reviewLanding(false) : execute('land'),
          }
        : null,
    acknowledgeLanding: landing ? () => reviewLanding(true) : null,
    commands,
    pushBase: (ready: () => boolean, failed?: (failure: BasePushFailure) => void, expected?: LandingFollowUp) =>
      execute('push-base', ready, failed, expected),
    run: (action: GitAction | RecoveryAction, expectedBranch?: string) =>
      execute(action, undefined, undefined, undefined, expectedBranch),
    id: JSON.stringify([checkout, task?.id, base]),
    load: () => baseChoices(client, cwd, base),
    rebaseCurrent: () => (base ? execute({ destination: base }) : undefined),
    choose(branch: string, destination: string) {
      if (!current() || !canChange) return
      if (destination === base) return notify(desktopText(locale, 'command_palette.rebase_base_unchanged', { base }))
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
  picker?: string,
  expectedBranch?: string,
  locale: DesktopLocale = 'en',
  verifyRoot?: () => Promise<boolean>,
) {
  const active = () => client.connected && current() && storage.getItem(key) === null
  if (!active()) throw new Error('The selected checkout or pending sync changed.')
  if (action === 'pull') {
    if (expectedBranch) {
      const branch = await inspectBranches(client, cwd)
      if (!active() || !branch?.can_pull || branch.current !== expectedBranch)
        throw new Error('The suggested pull is no longer available. Check the branch.')
    }
    if (verifyRoot && (!(await verifyRoot()) || !active())) throw new Error('The terminal checkout changed.')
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
    return desktopText(locale, 'git_panel.pulled')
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
    if (expectedBranch && snapshot.branch !== expectedBranch)
      throw new Error('The suggested push branch changed. Check the checkout.')
    const historyHead = snapshot.head ? undefined : await readCommitHead(client, cwd)
    if (!active()) throw new Error('Could not confirm the selected checkout.')
    await pushReviewedBranch(client, cwd, base, { reviewed: snapshot, historyHead }, active, 'standalone', verifyRoot)
    return 'Push completed.'
  }
  if (!snapshot.upstream) throw new Error('This branch has no upstream.')
  return runGitSync(client, cwd, base, { kind: 'sync', reviewed: snapshot, picker }, storage, key, current, {
    locale, verifyRoot,
  })
}

type RecoveryAction = 'abort' | 'merge' | 'resolved' | 'review' | 'save'
export function paletteGitEntries(
  recovery: string | null,
  taskId?: string,
): readonly (readonly [GitAction | RecoveryAction, string, string])[] {
  if (recovery === null) return gitCommands
  const details = syncDetails(recovery)
  if (details?.baseTaskId !== undefined && details.baseTaskId !== taskId) return []
  const rows: [RecoveryAction, string, string][] = []
  if (details?.completed) {
    if (details.canSave) rows.push(['save', 'Retry saving base branch', 'git rebase save base branch'])
    rows.push(['resolved', 'I checked the task settings', 'git rebase base branch checked dismiss'])
    return rows
  }
  if (taskId && details?.conflict)
    rows.push(['review', details.resolvingBase ? 'Resolve in chat' : 'Review sync conflict…',
      'git pull rebase merge review conflict files resolve in chat'])
  if (details?.resolvingBase) return rows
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

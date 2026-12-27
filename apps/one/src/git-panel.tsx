import { DesktopLanguage, desktopText } from './desktop-language'
import { useGitShortcuts, useGitModalKeys } from './use-git-shortcuts'
import { panelFileOwner } from './panel-layout'
import { panelFile } from './panel-tabs'
import { SurfaceActions, SurfaceStrip } from './surface-chooser'
import type { GitRecoveryPanel } from './task-panel'
import { GitSyncConflict } from './git-sync-conflict'
import { GitActionIcon } from './git-action-icon'
import { gitPanelPrimary } from './git-panel-primary'
import { createButton } from 'onyxia/pandacss'
import { useTaskPanelHandoff, WaitingTaskPanel } from './task-panel-focus'
import { pickerConflict, preparePickerResolution, syncCheckout } from './palette-sync'
import { AutoResolveSync, GitPanelEnabled, PrepareSyncDraft } from './git-panel-toggle'
import { DesktopSidePanel } from './desktop-side-panel'
import { reviewNavigation } from './review-navigation'
import { useCommitOverview } from './git-commit-overview'
import { ReviewFiles } from './review-files'
import { generateSubject, resumePanelCommitReview } from './git-dialog-actions'
import { replaceSyncRecord, resolveSyncInChat, runGitSync, syncDetails, syncResolutionPrompt } from './git-sync'
import { verifyReviewedPatch, type ReviewedPatch } from './git-reviewed-patch'
import type { AgentSession, WakuClient } from '@waku/client'
import { AlertDialog, ContextMenu, TextArea } from 'one/ui'
import { useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import styles from './git-panel.style'
import {
  registerGitPanel,
  beginGitOperation,
  pendingGitOperation,
  watchGitCheckout,
  gitRecoveryWarning,
  type GitRecoveryIssue,
} from './git-operation'
import { pushReviewedBranch } from './git-push'
import { captureCommitBaseline, verifyCommitBaseline, type CommitBaseline } from './git-commit-baseline'
import { matchesCommitScope } from './git-commit-scope'
import { GitPanelTop } from './git-panel-top'
import { GitHistory } from './git-history'
import { GitBranchPicker } from './git-branch-picker'
import { GitLanding } from './git-landing'
import {
  clearCommitIntent,
  commitBranchWarning,
  readPendingCommit,
  recoverCommitDraft,
  parseCommitIntent,
  readCommitHead,
  saveCommitIntent,
} from './git-commit-journal'
import { discardGitFile, prepareDiscard, type GitDiscardTarget } from './git-discard'
import { GitFilePreview } from './git-file-preview'
import { editorKey, fileEditors } from './git-file-editors'
import type { FileAnnotations } from './plan-annotation-edit'
import { changeSections, discardPrompt } from './git-change-list'
import { GitChangeRow } from './git-change-row'
import { GitFileHover } from './git-file-hover'
import { gitRevealPath } from './git-reveal'
import { revealWorkspacePath } from './workspace-tree-actions.macos'
import { WorkspaceTree } from './workspace-tree'
import { workspaceTreeState } from './workspace-tree-state'
import { fileTreeParents } from './workspace-tree-data'
import { gitRoot, type GitFileTarget } from './git-file-content'
import { invalidateTaskWorkspace, subscribeWorkspaceInvalidation } from './workspace-invalidation'
import { WorkspaceReview } from './workspace-review'
import { readWorkspaceReview, reviewTarget, type ReviewTarget, type TurnReviewRequest } from './workspace-review-data'

const PrimaryButton = createButton(() => styles.primary)

type GitPanelProps = {
  client: WakuClient
  checkoutCurrent?: (destination?: string) => boolean
  cwd: string
  base: string | null
  daemon: string
  editorOwner?: string
  treeScope?: string | null
  treeOwner?: string
  remoteRecoveryScope?: string
  task: AgentSession
  openFile?: { id: string; target: GitFileTarget; finder?: boolean } | null
  rightPanel: boolean
  initialFiles?: boolean
  recoveryOnly?: GitRecoveryPanel
  turnReview?: TurnReviewRequest | null
  onTurnReviewConsumed?: (id: string) => void
  onFileOpenConsumed?: () => void
  onBackgroundWarning: (message: string) => void
  onWorkspaceChanged: () => void
  onResolveConflict: (prompt: string, destination?: string) => Promise<void>
  fileAnnotations?: FileAnnotations
  onClose: () => void
}

// Only a newly opened panel waits. The initiating panel keeps its draft and progress UI.
export function GitPanel(props: GitPanelProps) {
  const enabled = useContext(GitPanelEnabled) && !props.rightPanel && !props.recoveryOnly
  const checkout = JSON.stringify([props.daemon, props.cwd])
  const [waiting, setWaiting] = useState(() => pendingGitOperation(checkout))
  useEffect(() => {
    if (!waiting) return
    let active = true
    void waiting.then(() => {
      if (active) setWaiting(pendingGitOperation(checkout))
    })
    return () => {
      active = false
    }
  }, [waiting, checkout])
  const focusScope = JSON.stringify([checkout, props.task.id])
  const focus = useTaskPanelHandoff(focusScope, !!waiting)
  if (!waiting) return <ReadyGitPanel {...props} checkout={checkout} enabled={enabled} />
  if (!enabled && !props.rightPanel) return null
  return (
    <WaitingTaskPanel focus={focus} scope={focusScope}>
      <DesktopSidePanel
        surface={enabled ? 'git' : 'review'}
        aria-label="Git"
        tabIndex={-1}
        className={enabled ? styles.panel : styles.reviewPanel}
      >
        <div className={styles.header}>
          <strong>{enabled ? 'Git' : 'Review'}</strong>
          {enabled && (
            <>
              <button type="button" disabled>Review</button>
              <button type="button" disabled>Refresh</button>
            </>
          )}
          <button type="button" onClick={props.onClose}>
            Close
          </button>
        </div>
        <p role="status">Loading changes…</p>
      </DesktopSidePanel>
    </WaitingTaskPanel>
  )
}

function ReadyGitPanel({
  enabled,
  checkout,
  checkoutCurrent,
  client,
  cwd,
  base,
  daemon,
  editorOwner,
  treeScope = daemon === 'local' ? 'local' : null,
  treeOwner = treeScope ?? daemon,
  remoteRecoveryScope,
  task,
  openFile,
  rightPanel,
  initialFiles,
  recoveryOnly,
  turnReview,
  onTurnReviewConsumed,
  onFileOpenConsumed,
  onBackgroundWarning,
  onWorkspaceChanged,
  onResolveConflict,
  fileAnnotations,
  onClose,
}: GitPanelProps & { checkout: string; enabled: boolean }) {
  const locale = useContext(DesktopLanguage)
  const { view, dispatch } = useCommitOverview()
  const overview = view?.request.client === client && view.request.cwd === cwd ? view : null
  const [baseline, setBaseline] = useState<CommitBaseline | null>(null)
  const snapshot = baseline?.reviewed ?? null
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const panelScope = useRef({ client, cwd, daemon })
  panelScope.current = { client, cwd, daemon }
  async function revealFile(path: string) {
    setActionError(null)
    const current = () =>
      mounted.current &&
      panelScope.current.client === client &&
      panelScope.current.cwd === cwd &&
      panelScope.current.daemon === 'local'
    try {
      const absolute = await gitRevealPath(client, cwd, path)
      if (current()) revealWorkspacePath(absolute)
    } catch (cause) {
      if (current())
        setActionError(cause instanceof Error ? cause.message : 'Could not reveal file.')
    }
  }
  const [revision, setRevision] = useState(0)
  useEffect(
    () => subscribeWorkspaceInvalidation(client, task.id, () => setRevision((value) => value + 1)),
    [client, task.id],
  )
  const [pending, setPending] = useState(false)
  const [landingVersion, setLandingVersion] = useState(0)
  const [landingBusy, setLandingBusy] = useState(false)
  const updateLandingBusy = useCallback((value: boolean) => setLandingBusy(value), [])
  const busy = useRef(false)
  const shortcuts = useGitShortcuts('GitPanel', JSON.stringify([checkout, task.id]))
  const historySearch = useRef<HTMLInputElement>(null)
  const mounted = useRef(true)
  const ownsCheckout = () =>
    client.connected &&
    panelScope.current.client === client &&
    panelScope.current.cwd === cwd &&
    panelScope.current.daemon === daemon &&
    (checkoutCurrent?.() ?? true)
  const activeCheckout = () => mounted.current && ownsCheckout()
  const incognito = useRef(Boolean(task.incognito))
  incognito.current = Boolean(task.incognito)
  useLayoutEffect(() => {
    mounted.current = true
    return () => {
      mounted.current = false
    }
  }, [])
  const commitKey = `goddard.one.pending-commit:${checkout}`
  const syncKey = `goddard.one.pending-sync:${checkout}`
  function readSyncState() {
    try {
      return localStorage.getItem(syncKey)
    } catch {
      return 'unknown'
    }
  }
  const [syncState, setSyncState] = useState(readSyncState)
  const conflict = useMemo(() => syncDetails(syncState), [syncState])
  const ownsSync = conflict?.baseTaskId === undefined || conflict.baseTaskId === task.id
  const resolutionPrompt = syncResolutionPrompt(syncState)
  const prepareDraft = useContext(PrepareSyncDraft)
  const autoResolve = useContext(AutoResolveSync)
  async function recoverPicker(kind: 'resolve' | 'merge' | 'abort') {
    try {
      const scope = {
        client, daemon, cwd, current: activeCheckout,
        remoteOwner: remoteRecoveryScope,
      }
      const stopped = pickerConflict(scope, cwd, localStorage)
      if (!stopped || stopped.record !== syncState)
        throw new Error('The selected sync conflict changed.')
      setActionError(null)
      if (kind === 'resolve') {
        await preparePickerResolution(stopped, localStorage, (prompt, current) =>
          prepareDraft(stopped, prompt, current),
        )
      } else {
        const result = await syncCheckout(scope, stopped.target, true, localStorage, {
          kind, record: stopped.record,
        })
        setNotice(result)
      }
    } catch (cause) {
      reportGitIssue('sync', cause instanceof Error ? cause.message : 'Could not recover the sync.')
    }
  }
  const [pendingCommit, setPendingCommit] = useState(() => readPendingCommit(commitKey))
  const uncertain = pendingCommit !== null
  useEffect(
    () =>
      !enabled ? undefined : registerGitPanel(checkout, {
        available: () => !busy.current && !landingBusy && !pending && !uncertain && !syncState,
        changing(value) {
          if (!mounted.current) return
          busy.current = value
          setPending(value)
          if (!value) {
            if (!client.landingQueueAvailable) setLandingVersion((n) => n + 1)
            setSyncState(readSyncState())
            setPendingCommit(readPendingCommit(commitKey))
            setRevision((n) => n + 1)
          }
        },
      }),
    [enabled, checkout, landingBusy, pending, uncertain, syncState],
  )
  const commitIntent = useMemo(
    () => (task.incognito ? null : parseCommitIntent(pendingCommit, task.id)),
    [task.id, task.incognito, pendingCommit],
  )
  // A user edit (including clearing the input) always wins over receipt text.
  const [draft, setMessage] = useState<string | typeof commitIntent>(null)
  const message = typeof draft === 'string'
    ? draft
    : recoverCommitDraft(
        uncertain ? commitIntent : draft,
        task,
        snapshot?.head ?? baseline?.historyHead,
        snapshot?.branch,
      ).message
  const [pendingLabel, setPendingLabel] = useState<string | null>(null)
  const [confirmAll, setConfirmAll] = useState<CommitBaseline & {
    workingPatch: ReviewedPatch
  } | null>(null)
  const primary = gitPanelPrimary(snapshot)
  const blocked = pending || landingBusy || loading || uncertain || !!syncState
  const primaryDisabled = blocked || !primary || !!confirmAll

  const [discardTarget, setDiscardTarget] = useState<GitDiscardTarget | null>(null)
  const discard = discardTarget && discardPrompt(locale, discardTarget.scope)
  const commitAllKeys = useGitModalKeys(confirmAll, () => setConfirmAll(null), () => {
    if (!blocked && confirmAll) void commit(true)
  })
  const discardKeys = useGitModalKeys(discardTarget, () => setDiscardTarget(null), () => {
    if (!blocked && discardTarget && activeCheckout()) void confirmDiscard()
  })
  const [files, setFiles] = useState<{ root: string; target: GitFileTarget } | null>(
    initialFiles ? { root: cwd, target: { path: '', source: 'worktree' } } : null,
  )
  const revealRequest = useRef(0)
  async function revealInFiles(path: string) {
    const request = ++revealRequest.current
    const current = () =>
      mounted.current &&
      request === revealRequest.current &&
      panelScope.current.client === client &&
      panelScope.current.cwd === cwd
    setActionError(null)
    try {
      const root = await gitRoot(client, cwd)
      if (!current()) return
      const target: GitFileTarget = { path, source: 'worktree' }
      const tree = workspaceTreeState(treeOwner, task.id, root)
      tree.reveal(path, fileTreeParents(root, root, target), true)
      setFiles({ root, target })
    } catch (cause) {
      if (current())
        setActionError(cause instanceof Error ? cause.message : 'Could not reveal file.')
    }
  }
  const surfaces = useContext(SurfaceActions)
  const fileOwner = panelFileOwner(treeScope ?? treeOwner, task.id, cwd, !!task.incognito)
  const reviewTab = rightPanel ? surfaces?.tabs.find(tab => tab.kind === 'review' && tab.id === surfaces.active) : undefined
  const fileTab = initialFiles ? surfaces?.tabs.find(tab => tab.id === surfaces.active) : undefined
  const [localTarget, setFileTarget] = useState<GitFileTarget | null>(null)
  const fileTarget = fileTab ? panelFile(fileTab, fileOwner) : localTarget
  function selectFile(target: GitFileTarget) {
    if (fileTab && surfaces) {
      const dirty = !!fileTarget && fileEditors.pending(editorKey(editorOwner ?? daemon, cwd, fileTarget))
      surfaces.rememberFile(fileTab.id, fileOwner, target, dirty)
      return
    }
    setFileTarget(target)
  }
  const lastReview = useRef<ReviewedPatch | null>(null)
  const rememberReview = useCallback((reviewed: ReviewedPatch) => {
    const { source } = reviewed.data
    if (source === 'uncommitted' || source === 'staged' || source === 'unstaged')
      lastReview.current = reviewed
  }, [])
  const [reviewOpen, setReviewOpen] = useState<{
    target: ReviewTarget | null
    turn?: TurnReviewRequest
  } | null>(rightPanel && !initialFiles && !openFile && !turnReview ? { target: null } : null)
  useEffect(() => {
    if (!turnReview || turnReview.client !== client || turnReview.cwd !== cwd ||
        turnReview.source.lastTurn.session_id !== task.id || !activeCheckout()) return
    revealRequest.current++
    setFiles(null)
    setFileTarget(null)
    setReviewOpen({ target: null, turn: turnReview })
    onTurnReviewConsumed?.(turnReview.id)
  }, [turnReview, client, cwd, task.id])
  useEffect(() => {
    if (!openFile) {
      // A request invalidated by a checkout change must not strand an empty strip.
      if (initialFiles && !fileTab && surfaces) surfaces.choose('files')
      return
    }
    revealRequest.current++
    if (!initialFiles) setFiles(null)
    setReviewOpen(null)
    if (initialFiles && !fileTab && surfaces)
      surfaces.openDocument(fileOwner, openFile.target, !!openFile.finder)
    else selectFile(openFile.target)
    onFileOpenConsumed?.()
  }, [openFile?.id])
  const [notice, setNotice] = useState<string | null>(null)
  const showingChanges = useRef(false)
  useLayoutEffect(() => {
    showingChanges.current = enabled && !overview && !files && !fileTarget && !reviewOpen
  }, [enabled, overview, files, fileTarget, reviewOpen])

  function reportGitIssue(issue: GitRecoveryIssue, detail?: string) {
    const samePanel = mounted.current && panelScope.current.client === client &&
      panelScope.current.cwd === cwd && panelScope.current.daemon === daemon
    if (samePanel && detail) setActionError(detail)
    if (samePanel && showingChanges.current) return
    const owner = { title: task.title, incognito: task.incognito || incognito.current }
    onBackgroundWarning(gitRecoveryWarning(issue, owner, daemon !== 'local'))
  }

  async function sync(kind: 'sync' | 'merge' | 'abort' | 'save' = 'sync') {
    if (!activeCheckout() || busy.current || landingBusy) return
    if (conflict?.picker && (kind === 'merge' || kind === 'abort')) return recoverPicker(kind)
    const action =
      kind === 'sync'
        ? !loading && !uncertain && !syncState && snapshot?.upstream && snapshot.upstream.behind > 0
          ? ({ kind, reviewed: snapshot, picker: autoResolve ? cwd : undefined } as const)
          : null
        : syncState
          ? ({ kind, record: syncState } as const)
          : null
    if (!action) return
    const finish = beginGitOperation(checkout)
    if (!finish) return
    busy.current = true
    setPending(true)
    setPendingLabel({
      sync: desktopText(locale, 'git_panel.syncing_rebase'),
      merge: desktopText(locale, 'git_panel.syncing_merge'),
      abort: desktopText(locale, 'git_panel.aborting'),
      save: 'Saving…',
    }[kind])
    setActionError(null)
    setNotice(null)
    let stopped: ReturnType<typeof pickerConflict> = null
    const visit = watchGitCheckout(client, activeCheckout)
    try {
      const result = await runGitSync(
        client,
        cwd,
        base,
        action,
        localStorage,
        syncKey,
        visit.current,
        () => !visit.interrupted() && ownsCheckout(),
      )
      setNotice(result)
      if (result === null && kind === 'sync' && autoResolve && visit.current())
        stopped = pickerConflict({ client, daemon, cwd, current: activeCheckout,
          remoteOwner: remoteRecoveryScope }, cwd, localStorage)
      if (result === null && !stopped && recoveryOnly !== 'sync') reportGitIssue('conflict')
      if (result && (kind === 'merge' || kind === 'save') && conflict?.destination)
        onWorkspaceChanged()
    } catch (cause) {
      reportGitIssue(
        'sync',
        `${cause instanceof Error ? cause.message : 'Could not confirm sync.'} Check the checkout before continuing.`,
      )
    } finally {
      visit.stop()
      setSyncState(readSyncState())
      finish()
      busy.current = false
      setPendingLabel(null)
      setPending(false)
      setRevision((value) => value + 1)
    }
    if (stopped) autoResolve?.(stopped)
  }

  async function resolveInChat() {
    if (!syncState || !resolutionPrompt || !activeCheckout() || busy.current || landingBusy) return
    if (conflict?.picker) return recoverPicker('resolve')
    const finish = beginGitOperation(checkout)
    if (!finish) return
    busy.current = true
    setPending(true)
    setActionError(null)
    const visit = watchGitCheckout(client, activeCheckout)
    try {
      await resolveSyncInChat(
        client, cwd, localStorage, syncKey, syncState,
        // A remote base edit remounts the panel. Only the expected new base
        // can finish this handoff, on the original task and connection.
        (destination) => destination && checkoutCurrent
          ? !visit.interrupted() && checkoutCurrent(destination)
          : visit.current(),
        onResolveConflict,
      )
      if (conflict?.destination) onWorkspaceChanged()
    } catch (cause) {
      reportGitIssue(
        'resolution',
        cause instanceof Error ? cause.message : 'Could not prepare the resolution prompt.',
      )
    } finally {
      visit.stop()
      setSyncState(readSyncState())
      finish()
      busy.current = false
      setPending(false)
    }
  }

  async function push() {
    if (
      !activeCheckout() ||
      busy.current ||
      landingBusy ||
      loading ||
      uncertain ||
      syncState ||
      !baseline?.reviewed.can_push ||
      confirmAll
    )
      return
    const finish = beginGitOperation(checkout)
    if (!finish) return
    busy.current = true
    setPending(true)
    setPendingLabel(desktopText(locale, 'commit.pushing'))
    setActionError(null)
    setNotice(null)
    const visit = watchGitCheckout(client, activeCheckout)
    try {
      await pushReviewedBranch(client, cwd, base, baseline, visit.current)
      setNotice(desktopText(locale, 'commit.pushed'))
    } catch (cause) {
      reportGitIssue(
        'push',
        cause instanceof Error
          ? cause.message
          : 'Could not confirm the push. Check the remote before retrying.',
      )
    } finally {
      visit.stop()
      finish()
      busy.current = false
      setPendingLabel(null)
      setPending(false)
      setRevision((value) => value + 1)
    }
  }

  async function fetchUpstream() {
    if (!activeCheckout()) return
    if (busy.current || landingBusy || loading || !snapshot?.upstream) return
    const finish = beginGitOperation(checkout)
    if (!finish) return
    busy.current = true
    setPending(true)
    setActionError(null)
    setNotice(null)
    try {
      const response = await client.request({
        type: 'workspace',
        operation: { type: 'fetchUpstream', cwd, base: snapshot.branch },
      })
      if (response.type !== 'workspace' || response.result.type !== 'bool')
        throw new Error('Could not confirm the fetch.')
      setNotice(response.result.value ? 'Upstream updated.' : 'No remote upstream to fetch.')
    } catch (cause) {
      reportGitIssue('fetch', cause instanceof Error ? cause.message : 'Could not fetch upstream.')
    } finally {
      finish()
      busy.current = false
      setPending(false)
      setRevision((value) => value + 1)
    }
  }

  async function commit(includeUnstaged: boolean) {
    if (
      busy.current ||
      landingBusy ||
      loading ||
      uncertain ||
      syncState ||
      !snapshot ||
      !activeCheckout()
    )
      return
    const review = includeUnstaged ? confirmAll : baseline
    const reviewed = review?.reviewed
    if (!review || !reviewed || !matchesCommitScope(reviewed, snapshot, includeUnstaged) ||
        primary !== (includeUnstaged ? 'confirm-all' : 'commit')) {
      setConfirmAll(null)
      setActionError('The checkout changed. Review the changes before committing.')
      return
    }
    const finish = beginGitOperation(checkout)
    if (!finish) return
    setConfirmAll(null)
    busy.current = true
    setPending(true)
    setPendingLabel(desktopText(locale, message.trim() ? 'commit.committing' : 'commit.generating_message'))
    setActionError(null)
    let receipt: string | undefined
    const patch = lastReview.current
    const visit = watchGitCheckout(client, activeCheckout)
    const confirmCheckout = () => {
      if (visit.interrupted())
        throw new Error('The daemon connection changed. Review the changes before committing.')
      if (!activeCheckout())
        throw new Error('The selected checkout changed. Review the changes before committing.')
    }
    try {
      let commitMessage = message.trim()
      if (!commitMessage) {
        commitMessage = await generateSubject(client, cwd, task, includeUnstaged, visit.current, locale)
        confirmCheckout()
        setMessage(commitMessage)
        setPendingLabel(desktopText(locale, 'commit.committing'))
      }
      const head = await readCommitHead(client, cwd)
      confirmCheckout()
      const headBefore = await verifyCommitBaseline(client, cwd, review, head)
      confirmCheckout()
      if (includeUnstaged && confirmAll) {
        await verifyReviewedPatch(client, cwd, confirmAll.workingPatch, true, true)
        confirmCheckout()
      }
      if (patch) {
        await verifyReviewedPatch(client, cwd, patch, includeUnstaged, reviewed.unstaged.length > 0)
        confirmCheckout()
      }
      const status = await client.request({
        type: 'workspace',
        operation: { type: 'inspectGitPanel', cwd, base },
      })
      if (
        status.type !== 'workspace' ||
        status.result.type !== 'gitPanel' ||
        gitPanelPrimary(status.result.snapshot) !== primary ||
        !matchesCommitScope(reviewed, status.result.snapshot, includeUnstaged)
      ) {
        setRevision((value) => value + 1)
        throw new Error(
          'Could not confirm the same branch, commit, and changes. Review them before committing.',
        )
      }
      if (lastReview.current !== patch)
        throw new Error('The review changed. Check the changes before committing.')
      confirmCheckout()
      if (incognito.current !== Boolean(task.incognito))
        throw new Error('Task privacy changed. Review the commit and try again.')
      try {
        receipt = saveCommitIntent(
          localStorage,
          commitKey,
          commitMessage,
          includeUnstaged,
          Boolean(task.incognito),
          headBefore,
          false,
          task.id,
          reviewed.branch,
        )
      } catch {
        const existing = readPendingCommit(commitKey)
        setPendingCommit(existing)
        throw new Error(
          typeof existing === 'string'
            ? 'Another commit needs review. Check the Git history before trying again.'
            : 'Could not save commit state. Check local storage and try again.',
        )
      }
      const response = await client.request({
        type: 'workspace',
        operation: {
          type: 'commit',
          cwd,
          message: commitMessage,
          include_unstaged: includeUnstaged,
          push: false,
        },
      })
      if (response.type !== 'workspace' || response.result.type !== 'ack')
        throw new Error('The daemon did not confirm the commit.')
      if (lastReview.current === patch) lastReview.current = null
      setMessage('')
      if (!clearCommitIntent(localStorage, commitKey, receipt))
        throw new Error('Commit confirmed. Another pending commit needs review.')
    } catch (cause) {
      if (receipt) {
        setMessage(null)
        setPendingCommit(readPendingCommit(commitKey) ?? receipt)
      }
      reportGitIssue('commit', cause instanceof Error ? cause.message : 'Could not confirm the commit.')
    } finally {
      visit.stop()
      finish()
      busy.current = false
      setPendingLabel(null)
      setPending(false)
      if (receipt) setRevision((value) => value + 1)
    }
  }

  async function runPrimary() {
    if (primaryDisabled || busy.current || !activeCheckout() || !snapshot || overview || discardTarget) return
    if (primary === 'sync') return sync()
    if (primary === 'push') return push()
    if (primary === 'commit') return commit(false)
    if (primary === 'confirm-all') {
      const visit = watchGitCheckout(client, activeCheckout)
      busy.current = true
      setPending(true)
      setActionError(null)
      try {
        const data = await readWorkspaceReview(client, cwd, 'unstaged')
        if (!visit.current()) return
        if (baseline) setConfirmAll({ ...baseline, workingPatch: { data } })
      } catch (cause) {
        if (activeCheckout())
          setActionError(cause instanceof Error ? cause.message : 'Could not review working changes.')
      } finally {
        visit.stop()
        busy.current = false
        setPending(false)
      }
    }
  }

  useEffect(() => {
    if (!enabled) return
    let active = true
    setLoading(true)
    setError(null)
    void client
      .request({
        type: 'workspace',
        operation: { type: 'inspectGitPanel', cwd, base },
      })
      .then(async (response) => {
        if (!active) return
        if (response.type !== 'workspace' || response.result.type !== 'gitPanel')
          throw new Error('Could not load Git status.')
        const next = response.result.snapshot
        const captured = next && await captureCommitBaseline(client, cwd, next, uncertain)
        if (!active) return
        setBaseline(captured)
        setLoading(false)
      })
      .catch((cause) => {
        if (active) {
          setBaseline(null)
          setError(cause instanceof Error ? cause.message : 'Could not load Git status.')
          setLoading(false)
        }
      })
    return () => {
      active = false
    }
  }, [enabled, client, cwd, base, revision, uncertain])

  useEffect(() => {
    if (!enabled) return
    let timer: ReturnType<typeof setTimeout> | undefined
    const refreshOnFocus = () => {
      if (document.visibilityState !== 'visible' || busy.current) return
      if (timer !== undefined) clearTimeout(timer)
      timer = setTimeout(() => {
        if (!busy.current) setRevision((value) => value + 1)
      }, 250)
    }
    window.addEventListener('focus', refreshOnFocus)
    document.addEventListener('visibilitychange', refreshOnFocus)
    return () => {
      if (timer !== undefined) clearTimeout(timer)
      window.removeEventListener('focus', refreshOnFocus)
      document.removeEventListener('visibilitychange', refreshOnFocus)
    }
  }, [enabled])

  async function confirmCommitHistory() {
    if (busy.current || loading || landingBusy || !activeCheckout()) return
    if (!baseline || typeof pendingCommit !== 'string') {
      setPendingCommit(readPendingCommit(commitKey))
      setActionError('Check the latest Git history before continuing.')
      setRevision(value => value + 1)
      return
    }
    busy.current = true
    setPending(true)
    setActionError(null)
    try {
      const refreshed = await resumePanelCommitReview({
        client, cwd, base, task, checkout,
        current: () => activeCheckout() && incognito.current === Boolean(task.incognito),
      }, baseline, localStorage, pendingCommit)
      if (!activeCheckout()) return
      setBaseline(refreshed)
      setMessage(previous => typeof previous === 'string' ? previous : commitIntent)
    } catch (cause) {
      if (activeCheckout())
        setActionError(cause instanceof Error ? cause.message : 'Could not confirm commit history.')
    } finally {
      busy.current = false
      if (mounted.current) {
        setPending(false)
        setPendingCommit(readPendingCommit(commitKey))
        setSyncState(readSyncState())
        setRevision(value => value + 1)
      }
    }
  }

  async function changeStage(path: string, staged: boolean) {
    if (!activeCheckout()) return
    if (busy.current || landingBusy || loading || uncertain || syncState || !snapshot) return
    const files = staged ? snapshot.staged : snapshot.unstaged
    if (!files.some((file) => file.path === path)) return
    const finish = beginGitOperation(checkout)
    if (!finish) return
    busy.current = true
    setPending(true)
    setActionError(null)
    try {
      const response = await client.request({
        type: 'workspace',
        operation: { type: staged ? 'unstageFile' : 'stageFile', cwd, path },
      })
      if (response.type !== 'workspace' || response.result.type !== 'ack')
        throw new Error('Could not update staging.')
    } catch (cause) {
      reportGitIssue('staging', cause instanceof Error ? cause.message : 'Could not update staging.')
    } finally {
      finish()
      busy.current = false
      setPending(false)
      setRevision((value) => value + 1)
    }
  }

  async function requestDiscard(path: string) {
    if (
      !snapshot ||
      busy.current ||
      landingBusy ||
      loading ||
      uncertain ||
      syncState ||
      !activeCheckout()
    )
      return
    busy.current = true
    setPending(true)
    setActionError(null)
    try {
      const target = await prepareDiscard(client, cwd, snapshot, path)
      if (activeCheckout()) setDiscardTarget(target)
    } catch (cause) {
      if (activeCheckout())
        setActionError(cause instanceof Error ? cause.message : 'Could not review the file.')
    } finally {
      busy.current = false
      setPending(false)
    }
  }

  async function confirmDiscard() {
    const target = discardTarget
    if (!target || busy.current || landingBusy || loading || uncertain || syncState) return
    const finish = beginGitOperation(checkout)
    if (!finish) return
    busy.current = true
    setPending(true)
    setActionError(null)
    setDiscardTarget(null)
    try {
      await discardGitFile(client, cwd, base, target, activeCheckout)
      onWorkspaceChanged()
    } catch (cause) {
      reportGitIssue('discard', cause instanceof Error ? cause.message : 'Could not discard changes.')
    } finally {
      finish()
      busy.current = false
      setPending(false)
      setRevision((value) => value + 1)
    }
  }

  async function ignoreFile(path: string) {
    if (!activeCheckout()) return
    if (busy.current || landingBusy || loading || uncertain || syncState || !snapshot) return
    if (![...snapshot.staged, ...snapshot.unstaged].some((file) => file.path === path)) return
    const finish = beginGitOperation(checkout)
    if (!finish) return
    busy.current = true
    setPending(true)
    setActionError(null)
    try {
      const response = await client.request({
        type: 'workspace',
        operation: { type: 'ignoreFile', cwd, path },
      })
      if (response.type !== 'workspace' || response.result.type !== 'ack')
        throw new Error('The daemon did not confirm the ignore rule.')
      onWorkspaceChanged()
    } catch (cause) {
      reportGitIssue(
        'ignore',
        `${cause instanceof Error ? cause.message : 'Could not update .gitignore.'} Check .gitignore before trying again.`,
      )
    } finally {
      finish()
      busy.current = false
      setPending(false)
      setRevision((value) => value + 1)
    }
  }

  useEffect(() => {
    if (fileTarget || reviewOpen) revealRequest.current++
  }, [fileTarget, reviewOpen])

  // File links and turn reviews share the panel slot even without Git history.
  // Let their requests mount first, then release the slot when the preview closes.
  useEffect(() => {
    if (recoveryOnly === 'sync' && !pending && (!ownsSync || !conflict?.conflict || conflict.picker)) {
      onClose()
      return
    }
    if (!enabled && !recoveryOnly && !files && !fileTarget && !reviewOpen && !turnReview && !openFile) onClose()
  }, [enabled, recoveryOnly, pending, ownsSync, conflict, files, fileTarget, reviewOpen, turnReview, openFile, onClose])

  if (reviewOpen)
    return (
      <DesktopSidePanel surface="review" aria-label="Git" tabIndex={-1} className={styles.reviewPanel}>
        {rightPanel && <SurfaceStrip />}
        <WorkspaceReview
          key={JSON.stringify([treeOwner, task.id, cwd, !!task.incognito, reviewOpen.turn?.id])}
          tree={workspaceTreeState(treeOwner, task.id, cwd)}
          navigation={reviewNavigation(treeOwner, task.id, cwd, !!task.incognito)}
          treeScope={treeScope}
          privateTask={!!task.incognito}
          local={daemon === 'local'}
          client={client}
          cwd={cwd}
          taskId={task.id}
          target={reviewOpen.target}
          turn={reviewOpen.turn}
          initialSource={reviewTab?.reviewSource}
          onSource={reviewTab && surfaces ? (source) => surfaces.rememberSource(reviewTab.id, source) : undefined}
          onReviewed={rememberReview}
          revision={revision}
          onClose={() => setReviewOpen(null)}
        />
      </DesktopSidePanel>
    )

  if (fileTarget)
    return (
      <DesktopSidePanel aria-label="Git" tabIndex={-1} className={styles.panel}>
        {rightPanel && <SurfaceStrip />}
        <GitFilePreview
          client={client}
          cwd={cwd}
          daemon={editorOwner ?? daemon}
          treeScope={treeScope}
          treeOwner={treeOwner}
          privateTask={!!task.incognito}
          taskId={task.id}
          workspaceRevision={revision}
          target={fileTarget}
          fileAnnotations={fileAnnotations && {
            ...fileAnnotations,
            current: () => activeCheckout() && fileAnnotations.current(),
          }}
          onOpen={selectFile}
          onClose={() => {
            if (fileTab?.document) return onClose()
            if (fileTab) surfaces?.rememberFile(fileTab.id, fileOwner, null)
            setFileTarget(null)
            setRevision((value) => value + 1)
          }}
        />
      </DesktopSidePanel>
    )

  const landing = task.workspace?.kind === 'worktree' && (
    <GitLanding
      key={landingVersion}
      current={activeCheckout}
      client={client}
      taskId={task.id}
      historyGeneration={task.history_generation ?? 0}
      incognito={!!task.incognito}
      cwd={cwd}
      daemon={daemon}
      remoteScope={remoteRecoveryScope}
      base={base}
      target={snapshot?.land_target?.branch ?? null}
      disabled={
        pending ||
        (!recoveryOnly && loading) ||
        uncertain ||
        !!syncState ||
        ['connecting', 'working', 'waiting', 'background'].includes(task.status)
      }
      onBusyChange={updateLandingBusy}
      onResolveConflict={onResolveConflict}
      onDismiss={recoveryOnly === 'landing' ? onClose : undefined}
      onWarning={onBackgroundWarning}
      showDialog={recoveryOnly === 'landing' || (!overview && !syncState)}
      onFile={(path) => setFileTarget({ path, source: 'worktree' })}
      onChanged={() => {
        setRevision((value) => value + 1)
        onWorkspaceChanged()
      }}
    />
  )
  if (recoveryOnly === 'landing') return landing || null
  const syncDialog = ownsSync && syncState && conflict?.conflict && !conflict.picker &&
    (recoveryOnly === 'sync' || (!conflict.resolvingBase && !overview)) && (
    <GitSyncConflict
      key={syncState}
      conflict={conflict.conflict}
      destination={conflict.destination}
      canMerge={conflict.canMerge}
      disabled={pending || landingBusy}
      resolvingBase={conflict.resolvingBase}
      onDismiss={recoveryOnly === 'sync' ? onClose : undefined}
      onFile={(path) => {
        if (!activeCheckout() || readSyncState() !== syncState) {
          setSyncState(readSyncState())
          setActionError('The pending sync changed. Check the checkout.')
          return
        }
        setFileTarget({ source: 'worktree', path })
      }}
      onAction={(action) => {
        const operation = action === 'resolve' ? resolveInChat() : sync(action)
        void operation.then(() => {
          if (recoveryOnly !== 'sync' || !activeCheckout()) return
          const latest = readSyncState()
          if (action !== 'merge' || latest === syncState || !syncDetails(latest)?.conflict)
            onClose()
        })
      }}
    />
  )
  if (recoveryOnly === 'sync') return syncDialog || null
  if (files)
    return (
      <DesktopSidePanel aria-label="Files" tabIndex={-1} className={styles.filesPanel}>
        {initialFiles ? <SurfaceStrip /> : <header className={styles.header}>
          <strong>Files</strong>
          <button type="button" onClick={() => setFiles(null)}>
            Close
          </button>
        </header>}
        <WorkspaceTree
          client={client}
          root={files.root}
          repository={files.root}
          target={files.target}
          tree={workspaceTreeState(treeOwner, task.id, files.root)}
          persistence={{ scope: treeScope, task: task.id, privateTask: !!task.incognito }}
          workspaceRevision={revision}
          panelWidth={0}
          local={daemon === 'local'}
          standalone
          revealSelection={files.target.path || undefined}
          onOpen={(target) => {
            setFiles({ ...files, target })
            selectFile(target)
          }}
        />
      </DesktopSidePanel>
    )

  if (!enabled) return null
  return (
    <DesktopSidePanel surface="git"
      aria-label="Git" tabIndex={-1}
      className={styles.splitPanel}
      onBlur={shortcuts.reset}
      onKeyDown={(event) => {
        if (
          overview &&
          event.key === 'Escape' &&
          !event.defaultPrevented &&
          !event.nativeEvent.isComposing
        ) {
          event.preventDefault()
          event.stopPropagation()
          dispatch({ type: 'close', request: overview.request })
          overview.request.restore()
          return
        }
        const target = event.target as HTMLElement
        if (!event.currentTarget.contains(target) ||
            target.closest('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]')) {
          shortcuts.reset()
          return
        }
        const shortcut = shortcuts.match(event, event.nativeEvent.isComposing, !!target.closest('input, textarea'))
        if (!shortcut || (shortcut === 'search' && !historySearch.current)) return
        event.preventDefault()
        event.stopPropagation()
        if (shortcut === 'primary') void runPrimary()
        else if (shortcut === 'search') historySearch.current?.focus()
      }}
    >
      <GitPanelTop overview={!!overview}>
        <div className={styles.header}>
          <strong>{snapshot?.branch ?? 'Git'}</strong>
          <button type="button" onClick={() => setReviewOpen({ target: null })}>
            Review
          </button>
          <button
            type="button"
            disabled={loading || pending}
            onClick={() => setRevision((value) => value + 1)}
          >
            Refresh
          </button>
          <button type="button" onClick={onClose}>
            Close
          </button>
        </div>
        {overview?.files && (
          <ReviewFiles
            key={overview.request.commit.sha}
            files={overview.files}
            completeContext={overview.completeContext}
            onSelectFile={(index) => dispatch({ type: 'select', request: overview.request, index })}
          />
        )}
        <div className={overview ? styles.hiddenChanges : undefined}>
          {error && <p role="alert">{error}</p>}
          {actionError && <p role="alert">{actionError}</p>}
          {notice && <p role="status">{notice}</p>}
          <GitBranchPicker
            client={client}
            cwd={cwd}
            checkoutKey={checkout}
            task={task}
            disabled={pending || landingBusy || loading || uncertain || !!syncState}
            revision={revision}
            onPendingChange={(value) => {
              busy.current = value
              setPending(value)
            }}
            onChanged={() => {
              invalidateTaskWorkspace(client, task.id)
              setRevision((value) => value + 1)
              onWorkspaceChanged()
            }}
          />
          {syncDialog}
          {syncState && !ownsSync && (
            <p role="alert">Open the task that started the base change to recover it.</p>
          )}
          {syncState && ownsSync && (
            <div role="alert">
              <p>
                {conflict?.completed
                  ? 'Git finished changing the base to ' +
                    conflict.destination +
                    '. Task settings may still need updating.'
                  : (conflict?.detail ??
                    'Sync may be incomplete. Check the checkout before continuing.')}
              </p>
              {conflict?.resolvingBase && (
                <p>Resolve in chat again to finish saving the base branch and preparing the draft.</p>
              )}
              {resolutionPrompt && (
                <button type="button" disabled={pending} onClick={() => void resolveInChat()}>
                  Resolve in chat
                </button>
              )}
              {conflict?.canMerge && (
                <button type="button" disabled={pending} onClick={() => void sync('merge')}>
                  Merge instead
                </button>
              )}
              {!conflict?.resolvingBase && (conflict?.completed ? (
                conflict.canSave && (
                  <button type="button" disabled={pending} onClick={() => void sync('save')}>
                    Retry saving base branch
                  </button>
                )
              ) : (
                <button type="button" disabled={pending} onClick={() => void sync('abort')}>
                  Abort sync
                </button>
              ))}
              <button
                type="button"
                disabled={pending}
                onClick={() => {
                  try {
                    if (pendingGitOperation(checkout)) return
                    replaceSyncRecord(localStorage, syncKey, syncState, null)
                    setSyncState(null)
                  } catch {
                    setSyncState(readSyncState())
                    setActionError('Could not update sync state.')
                  }
                }}
              >
                {conflict?.completed ? 'I checked the task settings' : 'I resolved the sync'}
              </button>
            </div>
          )}
          {snapshot?.upstream && (
            <div>
              <p>
                {snapshot.upstream.name} · {snapshot.upstream.ahead} ahead ·{' '}
                {snapshot.upstream.behind} behind
              </p>
              <button
                type="button"
                disabled={pending || landingBusy || loading}
                onClick={() => void fetchUpstream()}
              >
                Fetch upstream
              </button>
            </div>
          )}
          {snapshot && (
            <div className={styles.commitArea}>
              <TextArea
                className={styles.message}
                aria-label={desktopText(locale, 'commit.message')}
                placeholder={desktopText(locale, 'commit.message_placeholder')}
                value={message}
                readOnly={pending}
                onValueChange={setMessage}
              />
              <PrimaryButton aria-busy={!!pendingLabel} disabled={primaryDisabled} onClick={() => void runPrimary()}>
                <GitActionIcon
                  size={12}
                  name={pendingLabel ? 'loading' : primary === 'sync' || primary === 'push' ? primary : 'commit'}
                />
                {pendingLabel ?? desktopText(locale,
                  primary === 'sync' ? 'git_panel.sync_changes' :
                  primary === 'push' ? 'git_panel.push_changes' : 'git_panel.commit',
                )}
                {!primaryDisabled && (
                  <span className={styles.accessory}>
                    {shortcuts.hint('primary') && <span className={styles.shortcut}>{shortcuts.hint('primary')}</span>}
                    {primary === 'sync' && (
                      <>
                        {snapshot.upstream?.behind}
                        <GitActionIcon name="down" size={11} />
                      </>
                    )}
                  </span>
                )}
              </PrimaryButton>
            </div>
          )}
          <AlertDialog.Root
            open={!!confirmAll}
            onOpenChange={(open) => {
              if (!open) setConfirmAll(null)
            }}
          >
            <AlertDialog.Viewport>
              <AlertDialog.Backdrop />
              <AlertDialog.Popup
                className={styles.confirmCard}
                {...commitAllKeys}
              >
                <AlertDialog.Title className={styles.confirmTitle}>{desktopText(locale, 'git_panel.nothing_staged')}</AlertDialog.Title>
                <AlertDialog.Description className={styles.confirmText}>
                  {desktopText(locale, 'git_panel.nothing_staged_description')}
                </AlertDialog.Description>
                <div className={styles.confirmActions}>
                  <AlertDialog.Close className={styles.cancel}>{desktopText(locale, 'common.cancel')}</AlertDialog.Close>
                  {confirmAll && (
                    <button
                      type="button"
                      className={styles.confirm}
                      disabled={blocked}
                      onClick={() => void commit(true)}
                    >
                      {confirmAll.reviewed.unstaged.length === 1
                        ? desktopText(locale, 'git_panel.commit_all_one')
                        : desktopText(locale, 'git_panel.commit_all', { count: confirmAll.reviewed.unstaged.length })}
                    </button>
                  )}
                </div>
              </AlertDialog.Popup>
            </AlertDialog.Viewport>
          </AlertDialog.Root>
          {landing}
          {uncertain && (
            <div role="alert">
              {commitBranchWarning(commitIntent, snapshot?.branch)}{' '}
              {commitIntent?.push || !commitIntent
                ? 'The commit may have succeeded locally. Check local history and the remote before trying again.'
                : 'The commit outcome is unknown. Check the Git history before trying again.'}{' '}
              {commitIntent && (
                <p>
                  {commitIntent.headBefore === undefined
                    ? 'The previous HEAD was not recorded.'
                    : commitIntent.headBefore === null
                      ? 'No commit existed when history was checked.'
                      : `HEAD when history was checked: ${commitIntent.headBefore}.`}{' '}
                  {commitIntent.includeUnstaged
                    ? 'All changes were requested.'
                    : 'Staged changes were requested.'}
                </p>
              )}
              <button
                type="button"
                disabled={pending || loading || landingBusy}
                onClick={() => void confirmCommitHistory()}
              >
                I checked the history
              </button>
            </div>
          )}
          {!snapshot && !error && (
            <div
              className={styles.repositoryState}
              role="status"
              aria-label={loading ? desktopText(locale, 'activity.loading') : undefined}
            >
              {loading ? (
                <GitActionIcon name="loading" size={14} />
              ) : (
                desktopText(locale, 'git_panel.not_a_repository')
              )}
            </div>
          )}
          {snapshot &&
            changeSections(snapshot).map(({ label, heading, files, staged }) => (
              <section key={label} aria-label={desktopText(locale, label)}>
                {heading && <h3 className={styles.changeHeading}>{desktopText(locale, label)}</h3>}
                {files.map((file) => (
                  <GitFileHover
                    key={file.path}
                    client={client}
                    cwd={cwd}
                    path={file.path}
                    staged={staged}
                    additions={file.additions}
                    deletions={file.deletions}
                    revision={revision}
                  >
                    <ContextMenu.Root>
                      <ContextMenu.Trigger>
                        <GitChangeRow
                          file={file}
                          staged={staged}
                          blocked={blocked}
                          onReview={() => setReviewOpen({ target: reviewTarget(file.path, staged) })}
                          onStage={() => void changeStage(file.path, staged)}
                        />
                      </ContextMenu.Trigger>
                      <ContextMenu.Popup className={styles.fileMenu}>
                        <ContextMenu.Item
                          className={styles.fileMenuItem}
                          onClick={() => setReviewOpen({ target: reviewTarget(file.path, staged) })}
                        >
                          {desktopText(locale, 'git_panel.open_changes')}
                        </ContextMenu.Item>
                        <ContextMenu.Item
                          className={styles.fileMenuItem}
                          disabled={pending || landingBusy || loading || file.status.startsWith('D')}
                          onClick={() => setFileTarget({ path: file.path, source: 'worktree' })}
                        >
                          {desktopText(locale, 'git_panel.open_file')}
                        </ContextMenu.Item>
                        <ContextMenu.Item
                          className={styles.fileMenuItem}
                          disabled={
                            pending ||
                            landingBusy ||
                            loading ||
                            file.untracked ||
                            /^[ACR]/.test(file.status)
                          }
                          onClick={() => setFileTarget({ path: file.path, source: 'head' })}
                        >
                          {desktopText(locale, 'git_panel.open_file_head')}
                        </ContextMenu.Item>
                        <ContextMenu.Separator className={styles.fileMenuSeparator} />
                        <ContextMenu.Item
                          className={styles.fileMenuItem}
                          disabled={blocked}
                          onClick={() => void requestDiscard(file.path)}
                        >
                          {desktopText(locale, 'git_panel.discard_changes')}
                        </ContextMenu.Item>
                        <ContextMenu.Item
                          className={styles.fileMenuItem}
                          disabled={blocked}
                          onClick={() => void changeStage(file.path, staged)}
                        >
                          {desktopText(locale, staged ? 'git_panel.unstage_changes' : 'git_panel.stage_changes')}
                        </ContextMenu.Item>
                        <ContextMenu.Item
                          className={styles.fileMenuItem}
                          disabled={blocked}
                          onClick={() => void ignoreFile(file.path)}
                        >
                          {desktopText(locale, 'git_panel.add_to_gitignore')}
                        </ContextMenu.Item>
                        <ContextMenu.Separator className={styles.fileMenuSeparator} />
                        {daemon === 'local' && !file.status.startsWith('D') && (
                          <ContextMenu.Item
                            className={styles.fileMenuItem}
                            onClick={() => void revealFile(file.path)}
                          >
                            <svg
                              className={styles.fileMenuIcon}
                              viewBox="0 0 16 16"
                              aria-hidden="true"
                            >
                              <path
                                fill="currentColor"
                                fillRule="evenodd"
                                clipRule="evenodd"
                                d="M4.75488 2.1416C5.30942 2.14164 5.74594 2.23705 6.11816 2.38965C6.48323 2.53934 6.76728 2.73817 7.00391 2.9043L7.02148 2.91699C7.47057 3.23238 7.8162 3.47463 8.55176 3.47461H11.333C12.7194 3.47484 13.8311 4.61217 13.8311 6L13.875 6.38281H13.8594C14.8729 6.38292 15.5982 7.3629 15.3018 8.33203L14.0068 12.5586C13.7703 13.3297 13.0576 13.8563 12.251 13.8564H3.83984C3.4199 13.8564 3.04144 13.7174 2.73828 13.4883L2.67383 13.4346C1.99907 12.9811 1.55577 12.2065 1.55566 11.3311L0.941406 4.66699C0.941406 3.2792 2.05315 2.1419 3.43945 2.1416H4.75488ZM4.7627 7.42969C4.56039 7.42972 4.3807 7.5625 4.32129 7.75586L3.08594 11.7891C2.96123 12.1965 3.18214 12.6072 3.54883 12.7529C3.63476 12.7768 3.74102 12.7958 3.88184 12.8086H12.251C12.5974 12.8085 12.9033 12.5821 13.0049 12.251L14.2998 8.02539C14.3901 7.72947 14.1688 7.42979 13.8594 7.42969H4.7627ZM3.43945 3.19141C2.64724 3.1917 1.99121 3.84481 1.99121 4.66699L2.49316 10.1201L3.32031 7.44922C3.51452 6.81571 4.10008 6.38284 4.7627 6.38281H12.8252L12.7812 6C12.7812 5.22902 12.2045 4.607 11.4795 4.53223L11.333 4.52441H8.55176C8.05756 4.52442 7.64464 4.44062 7.2666 4.2793C6.91453 4.12896 6.6274 3.92345 6.41797 3.77637L6.40039 3.76367C6.16212 3.59639 5.96404 3.46151 5.71973 3.36133C5.54113 3.28812 5.32754 3.2289 5.05176 3.2041L4.75488 3.19141H3.43945Z"
                              />
                            </svg>
                            {desktopText(locale, 'common.reveal_in_finder')}
                          </ContextMenu.Item>
                        )}
                        <ContextMenu.Item
                          className={styles.fileMenuItem}
                          disabled={file.status.startsWith('D') || pending || landingBusy || loading}
                          onClick={() => void revealInFiles(file.path)}
                        >
                          {desktopText(locale, 'git_panel.reveal_in_files')}
                        </ContextMenu.Item>
                      </ContextMenu.Popup>
                    </ContextMenu.Root>
                  </GitFileHover>
                ))}
              </section>
            ))}
          <AlertDialog.Root
            open={discardTarget !== null}
            onOpenChange={(open) => {
              if (!open) setDiscardTarget(null)
            }}
          >
            <AlertDialog.Viewport>
              <AlertDialog.Backdrop />
              <AlertDialog.Popup className={styles.confirmCard} {...discardKeys}>
                <AlertDialog.Title className={styles.confirmTitle}>{discard?.title}</AlertDialog.Title>
                <AlertDialog.Description className={styles.confirmText}>
                  {discard?.description}
                </AlertDialog.Description>
                <div className={styles.confirmActions}>
                  <AlertDialog.Close className={styles.cancel}>
                    {desktopText(locale, 'common.cancel')}
                  </AlertDialog.Close>
                  <button
                    type="button"
                    className={styles.confirm}
                    disabled={blocked}
                    onClick={() => void confirmDiscard()}
                  >
                    {discard?.confirm}
                  </button>
                </div>
              </AlertDialog.Popup>
            </AlertDialog.Viewport>
          </AlertDialog.Root>
        </div>
      </GitPanelTop>
      <GitHistory
        local={daemon === 'local'}
        origin={snapshot?.origin_url ?? null}
        client={client}
        cwd={cwd}
        revision={revision}
        searchRef={historySearch}
        branch={snapshot?.branch ?? null}
        upstream={snapshot?.upstream ?? null}
        mergeBase={snapshot?.merge_base ?? null}
        baseBranch={
          task.workspace?.kind === 'newWorktree' || task.workspace?.kind === 'worktree'
            ? (task.workspace.baseBranch ?? null)
            : null
        }
        searchBase={
          task.workspace?.kind === 'newWorktree' ||
          (task.workspace?.kind === 'worktree' &&
            !task.workspace.borrowed &&
            task.detail_loaded !== false &&
            !task.turns.length &&
            !task.messages.length &&
            !task.provider_cursor)
        }
      />
    </DesktopSidePanel>
  )
}

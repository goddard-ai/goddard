import type { ReactNode } from 'react'
import { recordOperation } from './action-journal'
import { abortLabel, conflictSummary, retryBaseDraft } from './git-conflict-text'
import { DesktopLanguage, desktopText } from './desktop-language'
import { gitControlShortcut, useGitReviewShortcuts, useGitModalKeys } from './use-git-shortcuts'
import { panelFileOwner } from './panel-layout'
import { gitTabMessage, panelFile, type GitTabDraft } from './panel-tabs'
import { SurfaceActions } from './surface-chooser'
import type { TerminalGitDraft } from './terminal-git'
import type { GitRecoveryPanel } from './task-panel'
import { GitSyncConflict } from './git-sync-conflict'
import { GitActionIcon } from './git-action-icon'
import { gitPanelPrimary } from './git-panel-primary'
import { reviewTotals } from './workspace-review-summary'
import { createButton } from 'onyxia/pandacss'
import { useTaskPanelHandoff, WaitingTaskPanel } from './task-panel-focus'
import {
  acknowledgePanelSync,
  pickerConflict,
  preparePickerResolution,
  syncCheckout,
  syncReviewLabels,
  type BaseSyncReview,
} from './palette-sync'
import { AutoResolveSync, GitPanelEnabled, PrepareSyncDraft } from './git-panel-toggle'
import { DesktopSidePanel } from './desktop-side-panel'
import { reviewNavigation } from './review-navigation'
import { commitDisplay, commitForCheckout } from './git-commit-overview-state'
import { useCommitOverview } from './git-commit-overview'
import { ReviewFiles } from './review-files'
import { preparePanelCommit, resumePanelCommitReview } from './git-dialog-actions'
import { unconfirmedPickerTarget, resolveSyncInChat, runGitSync, syncDetails, syncResolutionPrompt } from './git-sync'
import {
  finishCommitReviews,
  matchingCommitReviews,
  rememberCommitReview,
  registerCommitReviews,
  type ReviewedPatch,
} from './git-reviewed-patch'
import type { AgentSession, WakuClient } from '@waku/client'
import { AlertDialog, TextArea } from 'one/ui'
import { useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import styles from './git-panel.style'
import {
  registerGitPanel,
  requireClearGitJournal,
  beginGitOperation,
  pendingGitOperation,
  watchGitCheckout,
  gitRecoveryWarning,
  type GitRecoveryIssue,
} from './git-operation'
import { pushReviewedBranch } from './git-push'
import { createGitPanelReader } from './git-panel-read'
import type { CommitBaseline } from './git-commit-baseline'
import { matchesCommitScope } from './git-commit-scope'
import { GitPanelTop } from './git-panel-top'
import { GitHistory } from './git-history'
import { GitBranchPicker } from './git-branch-picker'
import { GitLandingQueue } from './git-landing-queue'
import { GitLanding } from './git-landing'
import {
  clearCommitIntent,
  commitBranchWarning,
  confirmedPanelDraft,
  readPendingCommit,
  recoverCommitDraft,
  parseCommitIntent,
  saveCommitIntent,
} from './git-commit-journal'
import { discardGitFile, prepareDiscard, type GitDiscardTarget } from './git-discard'
import { GitFilePreview } from './git-file-preview'
import { editorKey, fileEditors } from './git-file-editors'
import type { FileAnnotations } from './plan-annotation-edit'
import { changeFocusTarget, changeSections, discardPrompt, type ChangeFocus } from './git-change-list'
import { GitChangeRow } from './git-change-row'
import { GitFileHover } from './git-file-hover'
import { gitRevealPath } from './git-reveal'
import { revealWorkspacePath } from './workspace-tree-actions.macos'
import { WorkspaceTree } from './workspace-tree'
import { workspaceTreeState } from './workspace-tree-state'
import { fileTreeParents, workspaceEditorTarget } from './workspace-tree-data'
import { gitRoot, type GitFileTarget } from './git-file-content'
import { invalidateCheckout, subscribeWorkspaceInvalidation } from './workspace-invalidation'
import { WorkspaceReview } from './workspace-review'
import { matchesTaskReview, readWorkspaceReview, reviewTarget, type ReviewTarget, type TaskReviewRequest } from './workspace-review-data'

const PrimaryButton = createButton(() => styles.primary)

type GitPanelProps = {
  checkoutHeader: ReactNode
  projectName?: string
  client: WakuClient
  checkoutCurrent?: (destination?: string) => boolean
  cwd: string
  base: string | null
  daemon: string
  editorOwner?: string
  treeScope?: string | null
  treeOwner?: string
  remoteRecoveryScope?: string
  openFile?: { id: string; target: GitFileTarget; finder?: boolean } | null
  rightPanel: boolean
  initialFiles?: boolean
  recoveryOnly?: GitRecoveryPanel
  reviewRequest?: TaskReviewRequest | null
  onReviewConsumed?: (id: string) => void
  onFileOpenConsumed?: () => void
  onBackgroundWarning: (message: string) => void
  onWorkspaceChanged: () => void
  fileAnnotations?: FileAnnotations
  onClose: () => void
} & ({
  task: AgentSession
  checkoutRevision: string | null
  terminal?: never
  onResolveConflict: (prompt: string, destination?: string, recheck?: () => Promise<void>) => Promise<void>
} | {
  task: null
  checkoutRevision?: never
  terminal: {
    pane: string
    privateTask: boolean
    draft: TerminalGitDraft
    recovered?: () => boolean
    onRecovered: () => void
    verifyRoot: () => Promise<boolean>
    refreshRoot: () => Promise<boolean>
  }
  onResolveConflict?: never
})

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
  const focusScope = JSON.stringify([checkout, props.task ? props.task.id : `terminal:${props.terminal.pane}`])
  const focus = useTaskPanelHandoff(focusScope, !!waiting)
  if (!waiting) return (
    <ReadyGitPanel
      key={JSON.stringify([focusScope, props.treeOwner, props.task?.incognito])}
      {...props}
      checkout={checkout}
      enabled={enabled}
    />
  )
  if (!enabled && !props.rightPanel) return null
  return (
    <WaitingTaskPanel focus={focus} scope={focusScope}>
      <DesktopSidePanel
        surface={enabled ? 'git' : 'review'}
        aria-label="Git"
        tabIndex={-1}
        className={!enabled ? styles.reviewPanel : props.checkoutHeader ? styles.splitPanel : styles.panel}
      >
        {props.checkoutHeader ?? <div className={styles.header}>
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
        </div>}
        <p role="status">Loading changes…</p>
      </DesktopSidePanel>
    </WaitingTaskPanel>
  )
}

function ReadyGitPanel({
  checkoutHeader,
  projectName,
  enabled,
  checkout,
  checkoutRevision,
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
  terminal,
  openFile,
  rightPanel,
  initialFiles,
  recoveryOnly,
  reviewRequest,
  onReviewConsumed,
  onFileOpenConsumed,
  onBackgroundWarning,
  onWorkspaceChanged,
  onResolveConflict,
  fileAnnotations,
  onClose,
}: GitPanelProps & { checkout: string; enabled: boolean }) {
  const locale = useContext(DesktopLanguage)
  const { view, dispatch, dismiss, historySearch } = useCommitOverview()
  // Terminal IDs scope panel state only. Daemon task fields stay absent.
  const surfaceId = task ? task.id : `terminal:${terminal.pane}`
  const privateFiles = terminal?.privateTask ?? Boolean(task?.incognito)
  const verifyRoot = terminal?.verifyRoot
  const refreshRoot = terminal?.refreshRoot
  const overview = commitForCheckout(view, { client, cwd, taskId: surfaceId })
  const treeState = overview && commitDisplay(overview)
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
  const [reader] = useState(createGitPanelReader)
  const refreshPanel = useCallback(() => {
    reader.invalidate()
    if (enabled) setLoading(true)
    setRevision((value) => value + 1)
  }, [reader, enabled])
  const refreshCheckout = useCallback(() => {
    if (!refreshRoot) return refreshPanel()
    void refreshRoot().then((unchanged) => {
      if (unchanged && mounted.current) refreshPanel()
    }).catch((cause) => {
      if (mounted.current) setError(cause instanceof Error ? cause.message : 'Could not refresh Git status.')
    })
  }, [refreshRoot, refreshPanel])
  useLayoutEffect(
    () => subscribeWorkspaceInvalidation(client, surfaceId, refreshPanel, cwd),
    [client, surfaceId, refreshPanel, cwd],
  )
  const [pending, setPending] = useState(false)
  const [landingVersion, setLandingVersion] = useState(0)
  const [landingBusy, setLandingBusy] = useState(false)
  const updateLandingBusy = useCallback((value: boolean) => setLandingBusy(value), [])
  const busy = useRef(false)
  const mounted = useRef(true)
  const ownsCheckout = () =>
    client.connected &&
    panelScope.current.client === client &&
    panelScope.current.cwd === cwd &&
    panelScope.current.daemon === daemon &&
    (checkoutCurrent?.() ?? true)
  const activeCheckout = () => mounted.current && ownsCheckout()
  async function checkTerminalRoot() {
    if (verifyRoot && (!(await verifyRoot()) || !activeCheckout()))
      throw new Error('The terminal checkout changed. Reopen the Git panel.')
  }
  const incognito = useRef(Boolean(task?.incognito))
  incognito.current = Boolean(task?.incognito)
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
  const [syncReview, setSyncReview] = useState<BaseSyncReview | null>(null)
  const syncTarget = useMemo(() => syncState && unconfirmedPickerTarget(syncState), [syncState])
  const checkedSync = syncReview?.record === syncState && syncReview.cwd === cwd ? syncReview : null
  const syncLabels = syncReviewLabels[locale]
  async function acknowledgeSync() {
    if (!syncState || busy.current || landingBusy || !activeCheckout()) return
    busy.current = true
    setPending(true)
    setActionError(null)
    try {
      const review = await acknowledgePanelSync(
        { client, daemon, cwd, current: activeCheckout, remoteOwner: remoteRecoveryScope, verifyRoot },
        syncState,
        localStorage,
        checkedSync ?? undefined,
      )
      if (activeCheckout()) setSyncReview(review)
    } catch (cause) {
      if (activeCheckout()) {
        setSyncReview(null)
        setActionError(cause instanceof Error ? cause.message : 'Could not update sync state.')
      }
    } finally {
      busy.current = false
      if (mounted.current) {
        setPending(false)
        setSyncState(readSyncState())
      }
    }
  }
  const ownsSync = conflict?.baseTaskId === undefined || conflict.baseTaskId === task?.id
  const resolutionPrompt = syncResolutionPrompt(syncState, locale)
  const prepareDraft = useContext(PrepareSyncDraft)
  const autoResolve = useContext(AutoResolveSync)
  async function recoverPicker(kind: 'resolve' | 'merge' | 'abort') {
    try {
      const scope = {
        client, daemon, cwd, current: activeCheckout,
        remoteOwner: remoteRecoveryScope, verifyRoot,
      }
      const stopped = pickerConflict(scope, cwd, localStorage)
      if (!stopped || stopped.record !== syncState)
        throw new Error('The selected sync conflict changed.')
      setActionError(null)
      if (kind === 'resolve') {
        await preparePickerResolution(
          stopped, localStorage, (prompt, current, recheck) => prepareDraft(stopped, prompt, current, recheck), locale,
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
  const recovered = terminal?.recovered
  const onRecovered = terminal?.onRecovered
  useEffect(() => {
    if (pending || uncertain || syncState !== null || !recovered) return
    try {
      if (recovered()) onRecovered?.()
    } catch {
      setActionError('Could not read Git recovery state. Reopen the Git panel.')
    }
  }, [pending, uncertain, syncState, recovered, onRecovered])
  function mutationCurrent(operation: 'sync' | 'change' = 'change') {
    if (!activeCheckout()) return false
    try {
      requireClearGitJournal(localStorage, checkout, operation)
      return true
    } catch (cause) {
      setPendingCommit(readPendingCommit(commitKey))
      setSyncState(readSyncState())
      throw cause
    }
  }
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
    () => (task && !task.incognito ? parseCommitIntent(pendingCommit, task.id) : null),
    [surfaceId, task?.incognito, pendingCommit],
  )
  const surfaces = useContext(SurfaceActions)
  const activeTab = enabled && task ? surfaces?.tabs.find(tab => tab.id === surfaces.active) : null
  const tabDraft = activeTab?.kind === 'git' ? activeTab.draft : terminal?.draft
  const draftOwner = JSON.stringify([treeOwner, surfaceId, checkout, privateFiles, checkoutRevision])
  // A user edit (including clearing the input) always wins over receipt text.
  const [draft, setMessage] = useState<string | GitTabDraft | typeof commitIntent>(
    () => !uncertain && tabDraft?.current?.owner === draftOwner ? tabDraft.current : null,
  )
  useLayoutEffect(() => {
    if (tabDraft && (uncertain || tabDraft.current?.owner !== draftOwner)) tabDraft.current = null
  }, [tabDraft, draftOwner, uncertain])
  const currentDraft = draft && typeof draft === 'object' && 'owner' in draft
    ? gitTabMessage(draft, draftOwner, snapshot?.branch)
    : draft
  const message = typeof currentDraft === 'string'
    ? currentDraft
    : recoverCommitDraft(
        uncertain ? commitIntent : currentDraft,
        task,
        snapshot?.head ?? baseline?.historyHead,
        snapshot?.branch,
        snapshot?.staged_revision,
      ).message
  const [pendingLabel, setPendingLabel] = useState<string | null>(null)
  const [confirmAll, setConfirmAll] = useState<CommitBaseline & {
    workingPatch: ReviewedPatch
    fileCount: number
  } | null>(null)
  const primary = gitPanelPrimary(snapshot)
  const blocked = pending || landingBusy || loading || uncertain || !!syncState
  const primaryDisabled = blocked || !primary || !!confirmAll
  const shortcuts = useGitReviewShortcuts(
    'GitPanel', client, checkout, surfaceId, enabled && !primaryDisabled && !overview ? baseline : null,
  )

  // A confirmation opened on the old socket must not survive a same-client
  // reconnect, including a disconnect while the two discard patches load.
  const changeFocus = useRef<ChangeFocus | null>(null)
  const discardConnection = useRef(Symbol())
  const [discardTarget, setDiscardTarget] = useState<(GitDiscardTarget & { connection: symbol }) | null>(null)
  useLayoutEffect(() => {
    const invalidate = () => {
      changeFocus.current = null
      discardConnection.current = Symbol()
      setDiscardTarget(null)
      setConfirmAll(null)
      setSyncReview(null)
    }
    invalidate()
    return client.subscribeConnectionState(state => {
      if (state !== 'connected') invalidate()
    })
  }, [client, checkout, surfaceId])
  const discard = discardTarget && discardPrompt(locale, discardTarget.scope)
  const commitAllKeys = useGitModalKeys(confirmAll, () => setConfirmAll(null), () => {
    if (!blocked && confirmAll) void commit(true)
  })
  const discardKeys = useGitModalKeys(discardTarget, () => setDiscardTarget(null), () => {
    if (!blocked && discardTarget && activeCheckout()) void confirmDiscard()
  })
  const [files, setFiles] = useState<{ root: string; target: GitFileTarget; reveal?: number } | null>(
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
      const tree = workspaceTreeState(treeOwner, surfaceId, root)
      tree.reveal(path, fileTreeParents(root, root, target), true)
      setFiles({ root, target, reveal: request })
    } catch (cause) {
      if (current())
        setActionError(cause instanceof Error ? cause.message : 'Could not reveal file.')
    }
  }
  const fileOwner = panelFileOwner(treeScope ?? treeOwner, surfaceId, cwd, privateFiles)
  const reviewTab = rightPanel ? surfaces?.tabs.find(tab => tab.kind === 'review' && tab.id === surfaces.active) : undefined
  const fileTab = initialFiles ? surfaces?.tabs.find(tab => tab.id === surfaces.active) : undefined
  const [localTarget, setFileTarget] = useState<GitFileTarget | null>(null)
  const fileTarget = fileTab ? panelFile(fileTab, fileOwner) : localTarget
  const fileRequest = useRef(0)
  function resolveFile(target: GitFileTarget, open: (resolved: GitFileTarget) => void) {
    const request = ++fileRequest.current
    if (target.source !== 'worktree' || target.root !== cwd) {
      open(target)
      return
    }
    const visit = watchGitCheckout(client, () => request === fileRequest.current && activeCheckout())
    void workspaceEditorTarget(client, cwd, target)
      .then((resolved) => {
        if (visit.current()) open(resolved)
        else if (mounted.current && fileRequest.current === request) onFileOpenConsumed?.()
      })
      .finally(visit.stop)
  }
  function selectFile(target: GitFileTarget) {
    fileRequest.current++
    if (fileTab && surfaces) {
      const scope = { daemon: editorOwner ?? daemon, cwd, taskId: surfaceId, privateTask: privateFiles }
      const dirty = !!fileTarget && fileEditors.pending(editorKey(scope, fileTarget))
      surfaces.rememberFile(fileTab.id, fileOwner, target, dirty)
      return
    }
    setFileTarget(target)
  }
  const sharedReviews = matchingCommitReviews(surfaces?.commitReviews, { client, checkout, task })
  const commitReviews = useMemo<{ current: readonly ReviewedPatch[] }>(
    () => sharedReviews ?? terminal?.draft.reviews ?? { current: [] },
    [sharedReviews, client, checkout, surfaceId, task?.incognito, terminal?.draft],
  )
  useLayoutEffect(
    () => sharedReviews ? undefined : registerCommitReviews({ client, checkout, task }, commitReviews),
    [commitReviews, sharedReviews],
  )
  const rememberReview = useCallback((reviewed: ReviewedPatch) => {
    commitReviews.current = rememberCommitReview(commitReviews.current, reviewed)
  }, [commitReviews])
  const requestedReview = reviewRequest && matchesTaskReview(reviewRequest, client, cwd, surfaceId)
    ? reviewRequest : null
  const [reviewOpen, setReviewOpen] = useState<{
    target: ReviewTarget | null
    request?: TaskReviewRequest
  } | null>(rightPanel && !initialFiles && !openFile && !requestedReview ? { target: null } : null)
  useEffect(() => {
    if (!reviewRequest) return
    if (!requestedReview || !activeCheckout()) {
      onReviewConsumed?.(reviewRequest.id)
      return
    }
    revealRequest.current++
    fileRequest.current++
    setFiles(null)
    setFileTarget(null)
    setReviewOpen({ target: null, request: reviewRequest })
    onReviewConsumed?.(reviewRequest.id)
  }, [reviewRequest, client, cwd, surfaceId])
  useEffect(() => {
    if (!openFile) {
      // A request invalidated by a checkout change must not strand an empty strip.
      if (initialFiles && !fileTab && surfaces) surfaces.choose('files')
      return
    }
    revealRequest.current++
    resolveFile(openFile.target, target => {
      if (!initialFiles) setFiles(null)
      if (target.source === 'worktree')
        workspaceTreeState(treeOwner, surfaceId, cwd).setVisible(false)
      setReviewOpen(null)
      if (initialFiles && !fileTab && surfaces)
        surfaces.openDocument(fileOwner, target, !!openFile.finder)
      else selectFile(target)
      onFileOpenConsumed?.()
    })
    return () => { fileRequest.current++ }
  }, [openFile?.id, client, cwd, fileOwner])
  const [notice, setNotice] = useState<string | null>(null)
  const showingChanges = useRef(false)
  useLayoutEffect(() => {
    showingChanges.current = enabled && !overview && !files && !fileTarget && !reviewOpen
  }, [enabled, overview, files, fileTarget, reviewOpen])

  const gitPane = useRef<HTMLElement>(null)
  const reviewButton = useRef<HTMLButtonElement>(null)

  function rememberFocus(destination: ChangeFocus['destination']) {
    const from = document.activeElement
    changeFocus.current = !from || from === document.body || gitPane.current?.contains(from) ||
      (discardTarget && from.closest('[role="alertdialog"]')) ? { from, destination } : null
  }

  // The file list unmounts for Review. Focus its loading panel first so
  // ReviewFiles can pass focus to the tree if the user is still there.
  useLayoutEffect(() => {
    const request = changeFocus.current
    if (!request) return
    const entering = request.destination === 'review'
    if (!entering && showingChanges.current && (pending || loading)) return
    changeFocus.current = null
    const panel = gitPane.current
    if (!panel || !activeCheckout() || !(entering ? reviewOpen : showingChanges.current)) return
    const active = document.activeElement
    const control = changeFocusTarget(request, panel, reviewButton.current, active === document.body ? null : active)
    control?.focus()
    if (control && control !== panel) control.scrollIntoView({ block: 'nearest' })
  }, [reviewOpen, pending, loading, snapshot, enabled, overview, files, fileTarget])

  function openChanges(target: ReviewTarget | null) {
    rememberFocus('review')
    setReviewOpen({ target })
  }

  function reportGitIssue(issue: GitRecoveryIssue, detail?: string) {
    const samePanel = mounted.current && panelScope.current.client === client &&
      panelScope.current.cwd === cwd && panelScope.current.daemon === daemon
    if (samePanel && detail) setActionError(detail)
    if (samePanel && showingChanges.current) return
    const owner = task && { title: task.title, incognito: task.incognito || incognito.current }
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
    const visit = watchGitCheckout(client, () => mutationCurrent('sync'))
    try {
      if (verifyRoot) await checkTerminalRoot()
      const result = await runGitSync(
        client,
        cwd,
        base,
        action,
        localStorage,
        syncKey,
        visit.current,
        { canInspectConflict: () => !visit.interrupted() && ownsCheckout(), locale, verifyRoot },
      )
      if (kind === 'sync') recordOperation(client, task, 'sync')
      setNotice(result)
      if (result === null && kind === 'sync' && autoResolve && visit.current())
        stopped = pickerConflict({ client, daemon, cwd, current: activeCheckout,
          remoteOwner: remoteRecoveryScope, verifyRoot }, cwd, localStorage)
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
      invalidateCheckout(client, cwd, task?.id)
    }
    if (stopped) autoResolve?.(stopped)
  }

  async function resolveInChat() {
    if (!onResolveConflict) return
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
        // A base edit remounts the panel. Only the expected new base
        // can finish this handoff, on the original task and connection.
        (destination) => destination && checkoutCurrent
          ? !visit.interrupted() && checkoutCurrent(destination)
          : visit.current(),
        (prompt, destination, _active, recheck) => onResolveConflict(prompt, destination, recheck),
        locale,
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
    const visit = watchGitCheckout(client, mutationCurrent)
    try {
      if (verifyRoot) await checkTerminalRoot()
      await pushReviewedBranch(client, cwd, base, baseline, visit.current, 'standalone', verifyRoot)
      recordOperation(client, task, 'push')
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
      invalidateCheckout(client, cwd, task?.id)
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
      if (verifyRoot) await checkTerminalRoot()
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
      invalidateCheckout(client, cwd, task?.id)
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
    const reviews = commitReviews.current
    const visit = watchGitCheckout(client, mutationCurrent)
    const current = () => {
      if (visit.interrupted())
        throw new Error('The daemon connection changed. Review the changes before committing.')
      if (commitReviews.current !== reviews)
        throw new Error('The review changed. Check the changes before committing.')
      if (incognito.current !== Boolean(task?.incognito))
        throw new Error('Task privacy changed. Review the commit and try again.')
      return mutationCurrent()
    }
    try {
      if (verifyRoot) await checkTerminalRoot()
      if (!current()) throw new Error('The selected checkout changed.')
      const { subject: commitMessage, headBefore, workingRevisionBefore } = await preparePanelCommit(
        { client, cwd, base, checkout, task, current, verifyRoot },
        { ...review, workingPatch: includeUnstaged && confirmAll ? confirmAll.workingPatch : null },
        reviews,
        includeUnstaged,
        message,
        () => setRevision((value) => value + 1),
        locale,
      )
      if (!current()) throw new Error('The selected checkout changed.')
      if (message && currentDraft && typeof currentDraft !== 'string' &&
          currentDraft.workingRevisionBefore &&
          currentDraft.workingRevisionBefore !== (includeUnstaged ? workingRevisionBefore : 'clean')) {
        setMessage(null)
        throw new Error('The working copy changed. Review the changes and enter a new commit message.')
      }
      if (!message.trim()) {
        setMessage(tabDraft
          ? { owner: draftOwner, branch: reviewed.branch, message: commitMessage }
          : commitMessage)
        setPendingLabel(desktopText(locale, 'commit.committing'))
      }
      try {
        receipt = saveCommitIntent(
          localStorage,
          commitKey,
          commitMessage,
          includeUnstaged,
          !task || Boolean(task.incognito),
          headBefore,
          false,
          task?.id,
          reviewed.branch,
          reviewed.staged_revision,
          workingRevisionBefore,
        )
        // From dispatch onward only the receipt can authorize recovery.
        if (tabDraft) tabDraft.current = null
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
      recordOperation(client, task, 'commit')
      finishCommitReviews(commitReviews, reviews, includeUnstaged)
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
      if (receipt) invalidateCheckout(client, cwd, task?.id)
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
        if (!data.patch && !data.numstat) throw new Error(desktopText(locale, 'commit.no_changes'))
        if (baseline) setConfirmAll({
          ...baseline,
          workingPatch: { data },
          fileCount: reviewTotals(data.numstat).files || baseline.reviewed.unstaged.length,
        })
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
    void reader.read(client, cwd, base, uncertain)
      .then((captured) => {
        if (!active || captured === undefined) return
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
  }, [reader, enabled, client, cwd, base, revision, uncertain])

  useEffect(() => {
    if (!enabled) return
    let timer: ReturnType<typeof setTimeout> | undefined
    const refreshOnFocus = () => {
      if (document.visibilityState !== 'visible' || busy.current) return
      if (timer !== undefined) clearTimeout(timer)
      timer = setTimeout(() => {
        if (busy.current) return
        setSyncState(readSyncState())
        setPendingCommit(readPendingCommit(commitKey))
        refreshCheckout()
      }, 250)
    }
    window.addEventListener('focus', refreshOnFocus)
    document.addEventListener('visibilitychange', refreshOnFocus)
    return () => {
      if (timer !== undefined) clearTimeout(timer)
      window.removeEventListener('focus', refreshOnFocus)
      document.removeEventListener('visibilitychange', refreshOnFocus)
    }
  }, [enabled, refreshCheckout, commitKey, syncKey])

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
      if (verifyRoot) await checkTerminalRoot()
      const { recoveredIntent, ...refreshed } = await resumePanelCommitReview({
        client, cwd, base, task, checkout, verifyRoot,
        current: () => activeCheckout() && incognito.current === Boolean(task?.incognito),
      }, baseline, localStorage, pendingCommit, syncState)
      if (!activeCheckout()) return
      setBaseline(refreshed)
      setMessage((previous) => {
        if (previous && typeof previous === 'object' && 'owner' in previous) {
          if (gitTabMessage(previous, draftOwner, refreshed.reviewed.branch) !== null) return previous
          previous = null
        }
        return confirmedPanelDraft(
          previous,
          recoveredIntent,
          task,
          refreshed.reviewed.head ?? refreshed.historyHead,
          refreshed.reviewed.branch,
          refreshed.reviewed.staged_revision,
        )
      })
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
    rememberFocus(reviewTarget(path, !staged))
    busy.current = true
    setPending(true)
    setActionError(null)
    try {
      if (verifyRoot) await checkTerminalRoot()
      if (!mutationCurrent()) return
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
      invalidateCheckout(client, cwd, task?.id)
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
      const connection = discardConnection.current
      const target = await prepareDiscard(client, cwd, snapshot, path)
      if (connection === discardConnection.current && mutationCurrent())
        setDiscardTarget({ ...target, connection })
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
    rememberFocus(reviewTarget(target.scope.path, !!target.scope.staged))
    busy.current = true
    setPending(true)
    setActionError(null)
    setDiscardTarget(null)
    try {
      if (verifyRoot) await checkTerminalRoot()
      await discardGitFile(
        client, cwd, base, target,
        () => target.connection === discardConnection.current && mutationCurrent(),
        verifyRoot,
      )
      onWorkspaceChanged()
    } catch (cause) {
      reportGitIssue('discard', cause instanceof Error ? cause.message : 'Could not discard changes.')
    } finally {
      finish()
      busy.current = false
      setPending(false)
      invalidateCheckout(client, cwd, task?.id)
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
      if (verifyRoot) await checkTerminalRoot()
      if (!mutationCurrent()) return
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
      invalidateCheckout(client, cwd, task?.id)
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
    if (!enabled && !recoveryOnly && !files && !fileTarget && !reviewOpen && !reviewRequest && !openFile) onClose()
  }, [enabled, recoveryOnly, pending, ownsSync, conflict, files, fileTarget, reviewOpen, reviewRequest, openFile, onClose])

  if (reviewOpen)
    return (
      <DesktopSidePanel ref={gitPane} surface="review" aria-label="Git" tabIndex={-1} className={styles.reviewPanel}>
        {checkoutHeader}
        <WorkspaceReview
          key={JSON.stringify([treeOwner, surfaceId, cwd, privateFiles, reviewOpen.request?.id])}
          tree={workspaceTreeState(treeOwner, surfaceId, cwd)}
          navigation={reviewNavigation(treeOwner, surfaceId, cwd, privateFiles)}
          treeVisit={reviewTab ? surfaces?.reviewTreeVisit : undefined}
          treeScope={treeScope}
          privateTask={privateFiles}
          local={daemon === 'local'}
          client={client}
          cwd={cwd}
          taskId={surfaceId}
          standalone={!!terminal}
          target={reviewOpen.target}
          request={reviewOpen.request}
          initialSource={reviewTab?.reviewSource}
          onSource={reviewTab && surfaces ? (source) => surfaces.rememberSource(reviewTab.id, source) : undefined}
          onReviewed={rememberReview}
          revision={revision}
          onClose={() => {
            rememberFocus(reviewOpen.target)
            setReviewOpen(null)
          }}
        />
      </DesktopSidePanel>
    )

  if (fileTarget)
    return (
      <DesktopSidePanel aria-label="Git" tabIndex={-1} className={styles.panel}>
        {checkoutHeader}
        <GitFilePreview
          projectName={projectName}
          client={client}
          cwd={cwd}
          daemon={editorOwner ?? daemon}
          treeScope={treeScope}
          treeOwner={treeOwner}
          privateTask={privateFiles}
          taskId={surfaceId}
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

  const landing = onResolveConflict && task?.workspace?.kind === 'worktree' && (
    <GitLanding
      key={landingVersion}
      current={activeCheckout}
      client={client}
      taskId={surfaceId}
      historyGeneration={task.history_generation ?? 0}
      incognito={!!task?.incognito}
      cwd={cwd}
      daemon={daemon}
      remoteScope={remoteRecoveryScope}
      base={base}
      target={snapshot?.land_target ? {
        ...snapshot.land_target,
        head: snapshot.head ?? baseline?.historyHead,
      } : null}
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
      checkout={{
        client, cwd, local: daemon === 'local',
        current: () => {
          if (activeCheckout() && readSyncState() === syncState) return true
          setSyncState(readSyncState())
          setActionError('The pending sync changed. Check the checkout.')
          return false
        },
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
        {checkoutHeader}
        {!initialFiles && <header className={styles.header}>
          <strong>{desktopText(locale, 'right_panel.files')}</strong>
          <button type="button" onClick={() => setFiles(null)}>
            {desktopText(locale, 'common.close')}
          </button>
        </header>}
        <WorkspaceTree
          projectName={projectName}
          key={JSON.stringify([treeOwner, surfaceId, files.root])}
          client={client}
          root={files.root}
          repository={initialFiles ? null : files.root}
          target={files.target}
          tree={workspaceTreeState(treeOwner, surfaceId, files.root)}
          persistence={{ scope: treeScope, task: surfaceId, privateTask: privateFiles }}
          workspaceRevision={revision}
          panelWidth={0}
          local={daemon === 'local'}
          standalone
          revealSelection={files.reveal}
          onOpen={(target) => {
            resolveFile(target, (resolved) => {
              setFiles({ root: files.root, target })
              selectFile(resolved)
              if (openFile) onFileOpenConsumed?.()
            })
          }}
        />
      </DesktopSidePanel>
    )

  if (!enabled) return null
  return (
    <DesktopSidePanel ref={gitPane} surface="git"
      aria-label="Git" tabIndex={-1}
      className={styles.splitPanel}
      onBlur={shortcuts.reset}
      onKeyDown={(event) => {
        const target = event.target as HTMLElement
        if (!event.currentTarget.contains(target) ||
            target.closest('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]')) {
          shortcuts.reset()
          return
        }
        const shortcut = gitControlShortcut(shortcuts, event, !!target.closest('input, textarea'))
        if (!shortcut || (shortcut === 'dismissPanel' && !overview) || (shortcut === 'search' && !historySearch.current)) return
        event.preventDefault()
        event.stopPropagation()
        if (shortcut === 'dismissPanel' && overview) dismiss(overview.request)
        else if (shortcut === 'primary') void runPrimary()
        else if (shortcut === 'search') historySearch.current?.focus()
      }}
    >
      {checkoutHeader}
      <GitPanelTop>
        {overview && (
          <>
            <div className={styles.changeHeading}>{desktopText(locale, 'git_panel.files')}</div>
            {treeState === 'loading' && (
              <div className={styles.treeLoading} role="status" aria-label={desktopText(locale, 'diff.loading')}>
                <GitActionIcon name="loading" size={12} />
              </div>
            )}
            {treeState === 'empty' && (
              <div className={styles.emptyTree}>{desktopText(locale, 'diff.no_changes')}</div>
            )}
            {overview.files && overview.files.length > 0 && (
              <ReviewFiles
                key={overview.request.commit.sha}
                files={overview.files}
                initialSelection={{
                  label: overview.files[overview.selected]?.label ?? null,
                  index: overview.selected,
                }}
                initialTree={overview.tree.folders}
                onTreeChange={overview.tree.rememberFolders}
                initialTreeOffset={overview.tree.offset}
                onTreeScroll={overview.tree.rememberOffset}
                completeContext={overview.completeContext}
                onSelectFile={(index) => dispatch({ type: 'select', request: overview.request, index })}
              />
            )}
          </>
        )}
        <div className={overview ? styles.hiddenChanges : styles.changes}>
          <div className={styles.header}>
            {!checkoutHeader && <strong>{snapshot?.branch ?? 'Git'}</strong>}
            <button ref={reviewButton} type="button" onClick={() => openChanges(null)}>
              {desktopText(locale, 'git_panel.open_changes')}
            </button>
            <button
              type="button"
              disabled={loading || pending}
              onClick={refreshCheckout}
            >
              {desktopText(locale, 'common.refresh')}
            </button>
            {!checkoutHeader && (
              <button type="button" onClick={onClose}>
                {desktopText(locale, 'common.close')}
              </button>
            )}
          </div>
          {error && <p role="alert">{error}</p>}
          {actionError && <p role="alert">{actionError}</p>}
          {notice && <p role="status">{notice}</p>}
          {task && <GitBranchPicker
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
              invalidateCheckout(client, cwd, task?.id)
              onWorkspaceChanged()
            }}
          />}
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
                  : conflict?.conflict
                  ? conflictSummary(locale, conflict.conflict)
                  : (conflict?.detail ??
                    'Sync may be incomplete. Check the checkout before continuing.')}
              </p>
              {conflict?.resolvingBase && (
                <p>{retryBaseDraft[locale]}</p>
              )}
              {resolutionPrompt && onResolveConflict && (
                <button type="button" disabled={pending} onClick={() => void resolveInChat()}>
                  {desktopText(locale, 'git_panel.resolve_in_chat')}
                </button>
              )}
              {conflict?.canMerge && (
                <button type="button" disabled={pending} onClick={() => void sync('merge')}>
                  {desktopText(locale, 'git_panel.merge_instead')}
                </button>
              )}
              {!conflict?.resolvingBase && (!conflict?.picker || conflict.conflict) && (conflict?.completed ? (
                conflict.canSave && (
                  <button type="button" disabled={pending} onClick={() => void sync('save')}>
                    Retry saving base branch
                  </button>
                )
              ) : (
                <button type="button" disabled={pending} onClick={() => void sync('abort')}>
                  {conflict?.conflict ? abortLabel(locale, conflict.conflict.in_progress) : 'Abort sync'}
                </button>
              ))}
              {syncTarget && checkedSync && (
                <p>{syncTarget.branch} · {checkedSync.head.slice(0, 12)} · {syncTarget.upstream}</p>
              )}
              <button
                type="button"
                disabled={pending || landingBusy}
                onClick={() => void acknowledgeSync()}
              >
                {syncTarget
                  ? checkedSync ? syncLabels.confirm : syncLabels.review
                  : conflict?.completed ? 'I checked the task settings' : 'I resolved the sync'}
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
          {task && <GitLandingQueue client={client} cwd={cwd} taskId={task.id} current={activeCheckout} />}
          <div className={styles.commitArea}>
            {snapshot && <>
              <TextArea
                className={styles.message}
                aria-label={desktopText(locale, 'commit.message')}
                placeholder={desktopText(locale, 'commit.message_placeholder')}
                value={message}
                readOnly={pending}
                onValueChange={value => {
                  if (tabDraft) {
                    const edit = { owner: draftOwner, branch: snapshot.branch, message: value }
                    tabDraft.current = edit
                    setMessage(edit)
                  } else setMessage(value)
                }}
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
            </>}
            {landing}
          </div>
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
                      {confirmAll.fileCount === 1
                        ? desktopText(locale, 'git_panel.commit_all_one')
                        : desktopText(locale, 'git_panel.commit_all', { count: confirmAll.fileCount })}
                    </button>
                  )}
                </div>
              </AlertDialog.Popup>
            </AlertDialog.Viewport>
          </AlertDialog.Root>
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
                    {(dismissPreview) => (
                      <GitChangeRow
                        file={file}
                        staged={staged}
                        blocked={blocked}
                        busy={pending || landingBusy || loading}
                        dismissPreview={dismissPreview}
                        onReview={() => openChanges(reviewTarget(file.path, staged))}
                        onStage={() => void changeStage(file.path, staged)}
                        onOpen={(source) => {
                          workspaceTreeState(treeOwner, surfaceId, cwd).setVisible(false)
                          setFileTarget({ path: file.path, source })
                        }}
                        onDiscard={() => void requestDiscard(file.path)}
                        onIgnore={() => void ignoreFile(file.path)}
                        onReveal={daemon === 'local' ? () => void revealFile(file.path) : undefined}
                        onShowFiles={() => void revealInFiles(file.path)}
                      />
                    )}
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
        taskId={surfaceId}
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
          task?.workspace?.kind === 'newWorktree' || task?.workspace?.kind === 'worktree'
            ? (task.workspace.baseBranch ?? null)
            : null
        }
        searchBase={
          task?.workspace?.kind === 'newWorktree' ||
          (task?.workspace?.kind === 'worktree' &&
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

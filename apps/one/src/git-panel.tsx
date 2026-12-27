import { useTaskPanelHandoff, WaitingTaskPanel } from './task-panel-focus'
import { GitPanelEnabled } from './git-panel-toggle'
import { DesktopSidePanel } from './desktop-side-panel'
import { reviewNavigation } from './review-navigation'
import { useCommitOverview } from './git-commit-overview'
import { ReviewFiles } from './review-files'
import { commitShortcut, generateSubject } from './git-dialog-actions'
import { replaceSyncRecord, runGitSync, syncDetails, syncResolutionPrompt } from './git-sync'
import { verifyReviewedPatch, type ReviewedPatch } from './git-reviewed-patch'
import type { AgentSession, WakuClient } from '@waku/client'
import { AlertDialog, ContextMenu, TextArea } from 'one/ui'
import { useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react'
import styles from './git-panel.style'
import { registerGitPanel, beginGitOperation, pendingGitOperation, watchGitCheckout } from './git-operation'
import { pushReviewedBranch, samePushTarget } from './git-push'
import { matchesCommitScope } from './git-commit-scope'
import { GitHistory } from './git-history'
import { GitBranchPicker } from './git-branch-picker'
import { GitLanding } from './git-landing'
import {
  acknowledgeCommit,
  clearCommitIntent,
  readPendingCommit,
  parseCommitIntent,
  readCommitHead,
  saveCommitIntent,
} from './git-commit-journal'
import { discardGitFile, prepareDiscard, type GitDiscardTarget } from './git-discard'
import { GitFilePreview } from './git-file-preview'
import type { AnnotationPassage } from './transcript-annotation'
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

type Snapshot = Extract<Awaited<ReturnType<WakuClient['request']>>, { type: 'workspace' }>['result']
type GitSnapshot = Extract<Snapshot, { type: 'gitPanel' }>['snapshot']

type GitPanelProps = {
  client: WakuClient
  checkoutCurrent?: () => boolean
  cwd: string
  base: string | null
  daemon: string
  editorOwner?: string
  treeScope?: string | null
  treeOwner?: string
  remoteRecoveryScope?: string
  task: AgentSession
  openFile?: { id: string; target: GitFileTarget } | null
  rightPanel: boolean
  turnReview?: TurnReviewRequest | null
  onTurnReviewConsumed?: (id: string) => void
  onFileOpenConsumed?: () => void
  onWorkspaceChanged: () => void
  onResolveConflict: (prompt: string) => Promise<void>
  onAnnotateFile?: (passage: AnnotationPassage, comment: string) => void
  onClose: () => void
}

// Only a newly opened panel waits. The initiating panel keeps its draft and progress UI.
export function GitPanel(props: GitPanelProps) {
  const enabled = useContext(GitPanelEnabled) && !props.rightPanel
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
  turnReview,
  onTurnReviewConsumed,
  onFileOpenConsumed,
  onWorkspaceChanged,
  onResolveConflict,
  onAnnotateFile,
  onClose,
}: GitPanelProps & { checkout: string; enabled: boolean }) {
  const { view, dispatch } = useCommitOverview()
  const overview = view?.request.client === client && view.request.cwd === cwd ? view : null
  const [snapshot, setSnapshot] = useState<GitSnapshot>(null)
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
  const historySearch = useRef<HTMLInputElement>(null)
  const mounted = useRef(true)
  const activeCheckout = () =>
    mounted.current &&
    client.connected &&
    panelScope.current.client === client &&
    panelScope.current.cwd === cwd &&
    panelScope.current.daemon === daemon &&
    (checkoutCurrent?.() ?? true)
  const incognito = useRef(Boolean(task.incognito))
  incognito.current = Boolean(task.incognito)
  useEffect(() => {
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
  const resolutionPrompt = syncResolutionPrompt(syncState)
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
    () => (task.incognito ? null : parseCommitIntent(pendingCommit)),
    [task.incognito, pendingCommit],
  )
  const [message, setMessage] = useState(() => (commitIntent ? commitIntent.message : ''))
  const [includeWorking, setIncludeWorking] = useState(commitIntent?.includeUnstaged ?? true)
  const [counts, setCounts] = useState<
    Extract<Snapshot, { type: 'commitSnapshot' }>['snapshot'] | null
  >(null)
  const canCommit =
    snapshot && (snapshot.staged.length > 0 || (includeWorking && snapshot.unstaged.length > 0))
  const [confirmAll, setConfirmAll] = useState<{
    reviewed: NonNullable<GitSnapshot>
    workingPatch: ReviewedPatch
    push: boolean
  } | null>(null)
  const confirmAllCancel = useRef<HTMLButtonElement | null>(null)
  const confirmAllReturnFocus = useRef<HTMLElement | null>(null)
  useEffect(() => {
    if (confirmAll) {
      confirmAllCancel.current?.focus()
    } else {
      confirmAllReturnFocus.current?.focus()
      confirmAllReturnFocus.current = null
    }
  }, [confirmAll])

  const [discardTarget, setDiscardTarget] = useState<GitDiscardTarget | null>(null)
  const [files, setFiles] = useState<{ root: string; target: GitFileTarget } | null>(null)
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
  const [fileTarget, setFileTarget] = useState<GitFileTarget | null>(null)
  const lastReview = useRef<ReviewedPatch | null>(null)
  const rememberReview = useCallback((reviewed: ReviewedPatch) => {
    const { source } = reviewed.data
    if (source === 'uncommitted' || source === 'staged' || source === 'unstaged')
      lastReview.current = reviewed
  }, [])
  const [reviewOpen, setReviewOpen] = useState<{
    target: ReviewTarget | null
    turn?: TurnReviewRequest
  } | null>(rightPanel && !openFile && !turnReview ? { target: null } : null)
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
    if (!openFile) return
    revealRequest.current++
    setFiles(null)
    setReviewOpen(null)
    setFileTarget(openFile.target)
    onFileOpenConsumed?.()
  }, [openFile?.id])
  const [notice, setNotice] = useState<string | null>(null)
  async function generateMessage(): Promise<void> {
    if (busy.current || landingBusy || loading || uncertain || syncState || !snapshot || !canCommit)
      return
    busy.current = true
    setPending(true)
    setActionError(null)
    try {
      const generated = await generateSubject(
        client,
        cwd,
        task,
        includeWorking && snapshot.unstaged.length > 0,
        activeCheckout,
      )
      if (!activeCheckout()) return
      setMessage(generated)
    } catch (cause) {
      setActionError(
        cause instanceof Error ? cause.message : 'Could not generate a commit message.',
      )
    } finally {
      busy.current = false
      setPending(false)
    }
  }

  async function sync(kind: 'sync' | 'merge' | 'abort' | 'save' = 'sync') {
    if (!activeCheckout() || busy.current || landingBusy) return
    const action =
      kind === 'sync'
        ? !loading && !uncertain && !syncState && snapshot?.upstream && snapshot.upstream.behind > 0
          ? ({ kind, reviewed: snapshot } as const)
          : null
        : syncState
          ? ({ kind, record: syncState } as const)
          : null
    if (!action) return
    const finish = beginGitOperation(checkout)
    if (!finish) return
    busy.current = true
    setPending(true)
    setActionError(null)
    setNotice(null)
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
      )
      setNotice(result)
      if (result && (kind === 'merge' || kind === 'save') && conflict?.destination)
        onWorkspaceChanged()
    } catch (cause) {
      setActionError(
        `${cause instanceof Error ? cause.message : 'Could not confirm sync.'} Check the checkout before continuing.`,
      )
    } finally {
      visit.stop()
      setSyncState(readSyncState())
      finish()
      busy.current = false
      setPending(false)
      setRevision((value) => value + 1)
    }
  }

  async function resolveInChat() {
    if (!resolutionPrompt || !activeCheckout() || busy.current || landingBusy) return
    const finish = beginGitOperation(checkout)
    if (!finish) return
    busy.current = true
    setPending(true)
    setActionError(null)
    try {
      if (localStorage.getItem(syncKey) !== syncState)
        throw new Error('The pending sync changed. Check the checkout.')
      await onResolveConflict(resolutionPrompt)
    } catch (cause) {
      if (activeCheckout()) {
        setSyncState(readSyncState())
        setActionError(cause instanceof Error ? cause.message : 'Could not prepare the resolution prompt.')
      }
    } finally {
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
      !snapshot?.can_push ||
      confirmAll
    )
      return
    const finish = beginGitOperation(checkout)
    if (!finish) return
    busy.current = true
    setPending(true)
    setActionError(null)
    setNotice(null)
    const visit = watchGitCheckout(client, activeCheckout)
    try {
      await pushReviewedBranch(client, cwd, base, snapshot, visit.current)
      setNotice('Push completed.')
    } catch (cause) {
      setActionError(
        cause instanceof Error
          ? cause.message
          : 'Could not confirm the push. Check the remote before retrying.',
      )
    } finally {
      visit.stop()
      finish()
      busy.current = false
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
      setActionError(cause instanceof Error ? cause.message : 'Could not fetch upstream.')
    } finally {
      finish()
      busy.current = false
      setPending(false)
      setRevision((value) => value + 1)
    }
  }

  async function commit(includeUnstaged: boolean, pushAfter: boolean) {
    const commitMessage = message.trim()
    if (
      busy.current ||
      landingBusy ||
      loading ||
      uncertain ||
      syncState ||
      !commitMessage ||
      !snapshot ||
      !activeCheckout()
    )
      return
    const reviewed = includeUnstaged ? confirmAll?.reviewed : snapshot
    if (!reviewed) return
    const finish = beginGitOperation(checkout)
    if (!finish) return
    setConfirmAll(null)
    busy.current = true
    setPending(true)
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
      const headBefore = await readCommitHead(client, cwd)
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
      if (
        pushAfter &&
        (!status.result.snapshot || !samePushTarget(reviewed, status.result.snapshot))
      )
        throw new Error('The push target changed. Review the branch and remote before committing.')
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
          pushAfter,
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
          push: pushAfter,
        },
      })
      if (response.type !== 'workspace' || response.result.type !== 'ack')
        throw new Error('The daemon did not confirm the commit.')
      if (lastReview.current === patch) lastReview.current = null
      setMessage('')
      if (!clearCommitIntent(localStorage, commitKey, receipt))
        throw new Error('Commit confirmed. Another pending commit needs review.')
    } catch (cause) {
      if (receipt) setPendingCommit(readPendingCommit(commitKey) ?? receipt)
      setActionError(cause instanceof Error ? cause.message : 'Could not confirm the commit.')
    } finally {
      visit.stop()
      finish()
      busy.current = false
      setPending(false)
      if (receipt) setRevision((value) => value + 1)
    }
  }

  function commitWithMessage(includeUnstaged: boolean, pushAfter: boolean) {
    if (includeUnstaged) setConfirmAll(null)
    if (
      includeUnstaged &&
      (!confirmAll || !matchesCommitScope(confirmAll.reviewed, snapshot, true))
    ) {
      setActionError('The branch, commit, or file list changed. Review them before committing.')
      return
    }
    void commit(includeUnstaged, pushAfter)
  }

  async function submitCommit(pushAfter = false) {
    if (busy.current || !activeCheckout() || pending || landingBusy || loading || uncertain || syncState || confirmAll || !snapshot)
      return
    if (!message.trim()) {
      void generateMessage()
      return
    }
    if (includeWorking && snapshot.unstaged.length) {
      const focus = document.activeElement as HTMLElement | null
      const visit = watchGitCheckout(client, activeCheckout)
      busy.current = true
      setPending(true)
      setActionError(null)
      try {
        const data = await readWorkspaceReview(client, cwd, 'unstaged')
        if (!visit.current()) return
        confirmAllReturnFocus.current = focus
        setConfirmAll({ reviewed: snapshot, workingPatch: { data }, push: pushAfter })
      } catch (cause) {
        if (activeCheckout())
          setActionError(cause instanceof Error ? cause.message : 'Could not review working changes.')
      } finally {
        visit.stop()
        busy.current = false
        setPending(false)
      }
    } else if (snapshot.staged.length) commitWithMessage(false, pushAfter)
  }

  useEffect(() => {
    if (!enabled) return
    let active = true
    setLoading(true)
    setCounts(null)
    setError(null)
    void client
      .request({
        type: 'workspace',
        operation: { type: 'inspectGitPanel', cwd, base },
      })
      .then((response) => {
        if (!active) return
        if (response.type !== 'workspace' || response.result.type !== 'gitPanel')
          throw new Error('Could not load Git status.')
        const next = response.result.snapshot
        setSnapshot(next)
        setLoading(false)
        if (next && (next.staged.length || next.unstaged.length)) {
          void client
            .request({ type: 'workspace', operation: { type: 'inspectCommit', cwd } })
            .then((reply) => {
              if (
                active &&
                reply.type === 'workspace' &&
                reply.result.type === 'commitSnapshot' &&
                reply.result.snapshot.branch === next.branch
              )
                setCounts(reply.result.snapshot)
            })
            .catch(() => {}) // Optional totals must not block editing or committing.
        }
      })
      .catch((cause) => {
        if (active) {
          setSnapshot(null)
          setError(cause instanceof Error ? cause.message : 'Could not load Git status.')
          setLoading(false)
        }
      })
    return () => {
      active = false
    }
  }, [enabled, client, cwd, base, revision])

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
      setActionError(cause instanceof Error ? cause.message : 'Could not update staging.')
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
      setActionError(cause instanceof Error ? cause.message : 'Could not discard changes.')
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
      setActionError(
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
    if (!enabled && !fileTarget && !reviewOpen && !turnReview && !openFile) onClose()
  }, [enabled, fileTarget, reviewOpen, turnReview, openFile, onClose])

  if (reviewOpen)
    return (
      <DesktopSidePanel surface="review" aria-label="Git" tabIndex={-1} className={styles.reviewPanel}>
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
          onReviewed={rememberReview}
          revision={revision}
          onClose={() => setReviewOpen(null)}
        />
      </DesktopSidePanel>
    )

  if (fileTarget)
    return (
      <DesktopSidePanel aria-label="Git" tabIndex={-1} className={styles.panel}>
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
          onAnnotate={onAnnotateFile
            ? (passage, comment) => {
                if (!activeCheckout()) throw new Error('The checkout changed. Select the passage again.')
                onAnnotateFile(passage, comment)
              }
            : undefined}
          onOpen={setFileTarget}
          onClose={() => {
            setFileTarget(null)
            setRevision((value) => value + 1)
          }}
        />
      </DesktopSidePanel>
    )

  if (!enabled) return null

  if (files)
    return (
      <DesktopSidePanel aria-label="Files" className={styles.filesPanel}>
        <header className={styles.header}>
          <strong>Files</strong>
          <button type="button" onClick={() => setFiles(null)}>
            Close
          </button>
        </header>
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
          revealSelection={files.target.path}
          onOpen={(target) => {
            setFiles({ ...files, target })
            setFileTarget(target)
          }}
        />
      </DesktopSidePanel>
    )

  return (
    <DesktopSidePanel surface="git"
      aria-label="Git" tabIndex={-1}
      className={styles.panel}
      onKeyDown={(event) => {
        if (confirmAll && event.key === 'Escape' && !event.defaultPrevented &&
            !event.nativeEvent.isComposing && event.currentTarget.contains(event.target as Node)) {
          event.preventDefault()
          event.stopPropagation()
          setConfirmAll(null)
          return
        }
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
        if (commitShortcut(event, event.nativeEvent.isComposing) === 'commit') {
          const target = event.target as HTMLElement
          if (event.defaultPrevented || !event.currentTarget.contains(target) ||
              target.closest('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]'))
            return
          event.preventDefault()
          event.stopPropagation()
          if (event.repeat || overview || discardTarget || confirmAll || busy.current ||
              pending || landingBusy || loading || uncertain || syncState || !snapshot)
            return
          if (snapshot.upstream && snapshot.upstream.behind > 0) void sync()
          else if (canCommit) void submitCommit()
          else if (!snapshot.staged.length && !snapshot.unstaged.length && snapshot.can_push) void push()
          return
        }
        if (
          event.key.toLowerCase() === 'f' &&
          event.metaKey &&
          !event.altKey &&
          !event.ctrlKey &&
          !event.shiftKey &&
          historySearch.current
        ) {
          event.preventDefault()
          event.stopPropagation()
          historySearch.current.focus()
        }
      }}
    >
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
        {loading && <p role="status">Loading changes…</p>}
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
        {syncState && (
          <div role="alert">
            <p>
              {conflict?.completed
                ? 'Git finished changing the base to ' +
                  conflict.destination +
                  '. Task settings may still need updating.'
                : (conflict?.detail ??
                  'Sync may be incomplete. Check the checkout before continuing.')}
            </p>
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
            {conflict?.completed ? (
              conflict.canSave && (
                <button type="button" disabled={pending} onClick={() => void sync('save')}>
                  Retry saving base branch
                </button>
              )
            ) : (
              <button type="button" disabled={pending} onClick={() => void sync('abort')}>
                Abort sync
              </button>
            )}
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
        {snapshot?.upstream && snapshot.upstream.behind > 0 && (
          <button
            type="button"
            disabled={pending || landingBusy || loading || uncertain || !!syncState}
            onClick={() => void sync()}
          >
            Sync
          </button>
        )}
        {task.workspace?.kind === 'worktree' && (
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
              loading ||
              uncertain ||
              !!syncState ||
              ['connecting', 'working', 'waiting', 'background'].includes(task.status)
            }
            onBusyChange={updateLandingBusy}
            onResolveConflict={onResolveConflict}
            onChanged={() => {
              setRevision((value) => value + 1)
              onWorkspaceChanged()
            }}
          />
        )}
        {uncertain && (
          <div role="alert">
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
              onClick={() => {
                const result = acknowledgeCommit(checkout, pendingCommit, activeCheckout)
                setPendingCommit(result.receipt)
                setActionError(result.error)
              }}
            >
              I checked the history
            </button>
          </div>
        )}
        {!loading && !error && !snapshot && <p>No Git repository found.</p>}
        {snapshot &&
          (
            [
              ['Staged', snapshot.staged, true],
              ['Changes', snapshot.unstaged, false],
            ] as const
          ).map(([label, files, staged]) => (
            <section key={label}>
              <h3>
                {label} ({files.length})
              </h3>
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
                      <button
                        className={styles.row}
                        type="button"
                        onClick={() => setReviewOpen({ target: reviewTarget(file.path, staged) })}
                      >
                        <span>{file.status}</span>
                        <span>{file.path}</span>
                        {(file.additions > 0 || file.deletions > 0) && (
                          <span
                            aria-label={`${file.additions} additions, ${file.deletions} deletions`}
                          >
                            +{file.additions} −{file.deletions}
                          </span>
                        )}
                      </button>
                    </ContextMenu.Trigger>
                    <ContextMenu.Popup className={styles.fileMenu}>
                      <ContextMenu.Item
                        className={styles.fileMenuItem}
                        onClick={() => setReviewOpen({ target: reviewTarget(file.path, staged) })}
                      >
                        Open changes
                      </ContextMenu.Item>
                      <ContextMenu.Item
                        className={styles.fileMenuItem}
                        disabled={pending || landingBusy || loading || file.status.startsWith('D')}
                        onClick={() => setFileTarget({ path: file.path, source: 'worktree' })}
                      >
                        Open file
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
                        Open file (HEAD)
                      </ContextMenu.Item>
                      <ContextMenu.Separator className={styles.fileMenuSeparator} />
                      <ContextMenu.Item
                        className={styles.fileMenuItem}
                        disabled={pending || landingBusy || loading || uncertain || !!syncState}
                        onClick={() => void requestDiscard(file.path)}
                      >
                        Discard changes
                      </ContextMenu.Item>
                      <ContextMenu.Item
                        className={styles.fileMenuItem}
                        disabled={pending || landingBusy || loading || uncertain || !!syncState}
                        onClick={() => void changeStage(file.path, staged)}
                      >
                        {staged ? 'Unstage changes' : 'Stage changes'}
                      </ContextMenu.Item>
                      <ContextMenu.Item
                        className={styles.fileMenuItem}
                        disabled={pending || landingBusy || loading || uncertain || !!syncState}
                        onClick={() => void ignoreFile(file.path)}
                      >
                        Add to .gitignore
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
                          Reveal in Finder
                        </ContextMenu.Item>
                      )}
                      <ContextMenu.Item
                        className={styles.fileMenuItem}
                        disabled={file.status.startsWith('D') || pending || landingBusy || loading}
                        onClick={() => void revealInFiles(file.path)}
                      >
                        Reveal in Files
                      </ContextMenu.Item>
                    </ContextMenu.Popup>
                  </ContextMenu.Root>
                  <button
                    type="button"
                    disabled={pending || landingBusy || loading || uncertain || !!syncState}
                    onClick={() => void changeStage(file.path, staged)}
                  >
                    {staged ? 'Unstage' : 'Stage'}
                  </button>
                </GitFileHover>
              ))}
            </section>
          ))}
        {snapshot && (
          <div>
            <button
              type="button"
              role="checkbox"
              aria-checked={includeWorking}
              className={styles.includeRow}
              disabled={
                pending || loading || landingBusy || uncertain || !!syncState || !!confirmAll
              }
              onClick={() => setIncludeWorking((value) => !value)}
            >
              <span className={styles.includeBox} aria-hidden="true">
                {includeWorking && (
                  <svg
                    width="12"
                    height="12"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  >
                    <path d="M20 6 9 17l-5-5" />
                  </svg>
                )}
              </span>
              <span className={styles.includeLabel}>Include unstaged</span>
              {counts && (
                <span className={styles.includeCounts}>
                  <span className={styles.includeAdded}>
                    +
                    {(includeWorking ? counts.additions : counts.staged_additions).toLocaleString(
                      'en-US',
                    )}
                  </span>
                  <span className={styles.includeRemoved}>
                    -
                    {(includeWorking ? counts.deletions : counts.staged_deletions).toLocaleString(
                      'en-US',
                    )}
                  </span>
                </span>
              )}
            </button>
            <TextArea
              aria-label="Commit message"
              placeholder="Commit message"
              value={message}
              readOnly={pending}
              onValueChange={setMessage}
              onKeyDown={(event) => {
                if (commitShortcut(event, event.nativeEvent.isComposing) !== 'generate') return
                event.preventDefault()
                event.stopPropagation()
                if (!event.repeat && !confirmAll) void generateMessage()
              }}
            />
            <button
              type="button"
              disabled={
                pending ||
                landingBusy ||
                loading ||
                uncertain ||
                !!syncState ||
                !!confirmAll ||
                !canCommit
              }
              onClick={() => void generateMessage()}
            >
              Generate message
            </button>
            {snapshot.can_push && (
              <button
                type="button"
                disabled={
                  pending || landingBusy || loading || uncertain || !!syncState || !!confirmAll
                }
                onClick={() => void push()}
              >
                Push
              </button>
            )}
            <button
              type="button"
              disabled={
                pending ||
                landingBusy ||
                loading ||
                uncertain ||
                !!syncState ||
                !message.trim() ||
                !canCommit
              }
              onClick={() => void submitCommit()}
            >
              {includeWorking && snapshot.unstaged.length
                ? 'Commit changes'
                : 'Commit staged changes'}
            </button>
            <button
              type="button"
              disabled={
                pending ||
                landingBusy ||
                loading ||
                uncertain ||
                !!syncState ||
                !!confirmAll ||
                !message.trim() ||
                !canCommit
              }
              onClick={() => void submitCommit(true)}
            >
              Commit and push
            </button>
            {confirmAll && (
              <div
                role="dialog"
                aria-label={confirmAll.push ? 'Commit all changes and push' : 'Commit all changes'}
              >
                <p>
                  {confirmAll.push
                    ? 'Commit all changes, including untracked files, and push?'
                    : 'Commit all changes, including untracked files?'}
                </p>
                <button
                  type="button"
                  disabled={pending || landingBusy || loading || uncertain || !!syncState}
                  onClick={() => commitWithMessage(true, confirmAll.push)}
                >
                  {confirmAll.push ? 'Commit all changes and push' : 'Commit all changes'}
                </button>
                <button ref={confirmAllCancel} type="button" onClick={() => setConfirmAll(null)}>
                  Cancel
                </button>
              </div>
            )}
          </div>
        )}
        <AlertDialog.Root
          open={discardTarget !== null}
          onOpenChange={(open) => {
            if (!open) setDiscardTarget(null)
          }}
        >
          <AlertDialog.Viewport>
            <AlertDialog.Backdrop />
            <AlertDialog.Popup className={styles.discardDialog}>
              <AlertDialog.Title>
                {discardTarget?.scope.deletesFile
                  ? 'Delete untracked changes?'
                  : 'Discard changes?'}
              </AlertDialog.Title>
              <AlertDialog.Description>
                {discardTarget?.scope.deletesFile
                  ? `This permanently deletes ${discardTarget.scope.path} and any contents, including staged and unstaged changes.`
                  : `This restores ${discardTarget?.scope.path ?? 'the file'} to HEAD, discarding its staged and unstaged changes.`}
              </AlertDialog.Description>
              <button
                type="button"
                disabled={pending || landingBusy || loading || uncertain || !!syncState}
                onClick={() => void confirmDiscard()}
              >
                {discardTarget?.scope.deletesFile ? 'Delete changes' : 'Discard changes'}
              </button>
              <AlertDialog.Close>Cancel</AlertDialog.Close>
            </AlertDialog.Popup>
          </AlertDialog.Viewport>
        </AlertDialog.Root>
      </div>
      <GitHistory
        local={daemon === 'local'}
        origin={snapshot?.origin_url ?? null}
        client={client}
        cwd={cwd}
        revision={revision}
        searchRef={historySearch}
        branch={snapshot?.branch ?? 'Current branch'}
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

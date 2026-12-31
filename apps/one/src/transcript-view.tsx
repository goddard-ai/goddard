import { usePromptLanding } from './use-prompt-landing'
import { FloatingStatus, StatusFooter } from './status-markers'
import { markerViewport } from './marker-viewport'
import { statusStore } from './status-store'
import { suggestions } from './suggestion-settings'
import { MessageSource } from './message-source'
import { autoPromptPrefix, createMessageSources } from './message-sources'
import { ReportMarker } from './report-marker'
import { measuredViewportTop } from './list-viewport'
import { emptyTaskGreeting } from './task-placeholder'
import { TranscriptBottom } from './transcript-bottom'
import { TranscriptRail, railViewport } from './transcript-rail'
import railStyles from './transcript-rail.style'
import { firstTranscriptMatch, turnDestination, type TurnNavigation } from './transcript-turn-navigation'
import { waitDeadline } from './compaction-wait'
import { CounselCard, type CounselCards } from './counsel-card'
import { emptyBossNotices, withBossNotices, type BossNotices } from './boss-notices'
import { emptyAdvice, spliceAdvice } from './counsel'
import { transcriptTail, workingRow, type PresentedRow } from './transcript-tail'
import { useWorkingIndicator, WorkingIndicator } from './working-indicator'
import type { SentPaste } from './sent-paste'
import { displayMessage } from './message-display'
import { StatusNotice } from './status-notice'
import { noticeLayout } from './transcript-notice'
import { ActivityDetails, ActivityReasoning, ActivitySection } from './activity-detail'
import { foldLabel, turnFolds, visibleTranscript } from './transcript-folds'
import type { BackgroundWork, WorkItem } from './background-work'
import { ActivityGroupHeader, ActivityHeader, ActivityWorkBadge, TurnFoldHeader } from './activity-header'
import { CheckoutLinks, ReviewFileLink } from './git-review-links'
import { activityDetailPath, earlierTranscriptReference, resolveTranscriptReference, transcriptReferencePath } from './file-finder-links'
import type { ReferenceContext } from '@waku/client'
import styles from './transcript-view.style'
import { outputFindRanges, type OutputFind } from './transcript-output-find'
import {
  activityRowDetail,
  activityDisclosureSections,
  activityHeaderTitle,
  atomVisibleText,
} from '@waku/client'
import { One, type VirtualListHandle } from 'one'
import { annotationSelection } from './annotation-offer'
import { BriefingFooter, useTranscriptBriefings } from './briefing-controls'
import { briefingReply } from './manual-briefing'
import { MessageFooter } from './message-footer'
import footer from './message-footer.style'
import { MessageMenu } from './message-menu'
import { MessageBubble } from './user-message-bubble'
import { TranscriptMarkdown } from './transcript-code-block'
import { useCommitOverview } from './git-commit-overview'
import type { CommitRequest } from './git-commit-overview-state'
import type { TurnReviewRequest } from './workspace-review-data'
import { TranscriptTurnChanges, TranscriptTurnChangesPending } from './transcript-turn-changes'
import type { CapturedTurnCheckpoint } from './checkpoint-coordinator'
import { Tooltip, VirtualList } from 'one/ui'
import { DesktopLanguage, desktopText } from './desktop-language'
import { useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import type { SavedTranscript } from './transcript-data'
import { groupOpen, hasActivityDetail, itemOpen, setDisclosure, liveTranscriptRows, transcriptRows } from './transcript-rows'
import type { LiveTranscript } from './live-transcript'
import type { CustomCommand, Message, QueuedMessage } from '@waku/client'
import { utf8Length } from './utf8'
import {
  assistantCopies,
  canCopyMessage,
  liveAssistantCopies,
  messageCopyText,
} from './message-copy'
import { createButton } from 'onyxia/pandacss'
import {
  capturePosition, firstLiveTurnRow, positionIndex, transcriptFollowEnd,
  watchesLiveTurn, type TranscriptPosition,
} from './transcript-position'
import { AttachmentContextMenu } from './attachment-context-menu.macos'
import { AttachmentPreview } from './attachment-preview'
import { PastedTextAttachment } from './pasted-text-attachment'
import { ActivityDiff, ActivityFileActions } from './activity-diff'
import { landingProgress, resumeLandingProgress } from './landing-command'
import { useSnapshot } from 'onyxia/valtio'
import { LandedNotice } from './landed-notice'
import { ActivityImage } from './activity-image'
import type { WakuClient } from '@waku/client'
import type { AgentSession } from '@waku/client'
import { forkableTurns, supportsConversationHistoryEditing } from './response-fork'
import { RewindEditor } from './rewind-editor'
import { rewindRecoveryNotice, type PendingRewind } from './rewind-workflow'
import { watchRewindableTurns, type RewindTarget } from './rewind-preflight'
import { WorkItemReferenceChips } from './work-item-reference-chips'
import { composerWorkItemRevision } from './composer-work-items'

const CopyButton = createButton(styles.copyButton)

function CopyRewindPrompt({ prompt }: { prompt: string }) {
  const [status, setStatus] = useState<string | null>(null)
  return (
    <>
      <button
        type="button"
        className="retry-button"
        onClick={() => {
          void One.Clipboard.setString(prompt).then(
            (copied) => setStatus(copied ? 'Copied edited message.' : 'Could not copy edited message.'),
            () => setStatus('Could not copy edited message.'),
          )
        }}
      >
        Copy edited message
      </button>
      {status && <span role="status">{status}</span>}
    </>
  )
}

function CopyMessage({ content }: { content: string }) {
  const [state, setState] = useState<'idle' | 'copied' | 'error'>('idle')
  useEffect(() => {
    if (state === 'idle') return
    const timer = setTimeout(() => setState('idle'), 2000)
    return () => clearTimeout(timer)
  }, [state])
  return (
    <CopyButton
      className="message-copy"
      type="button"
      aria-label={state === 'copied' ? 'Copied' : 'Copy message'}
      onClick={() => {
        void One.Clipboard.setString(content).then(
          (copied) => setState(copied ? 'copied' : 'error'),
          () => setState('error'),
        )
      }}
    >
      {state === 'copied' ? (
        <svg
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <path d="M20 6 9 17l-5-5" />
        </svg>
      ) : (
        <svg
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <rect width="14" height="14" x="8" y="8" rx="2" ry="2" />
          <path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2" />
        </svg>
      )}
      {state === 'error' && <span role="status">Could not copy message</span>}
    </CopyButton>
  )
}

export function TranscriptView({
  greeting,
  client,
  turnNavigation,
  onTurnPage,
  onTurnTail,
  revealLocalAttachments = false,
  onRunCodeBlock,
  onReviewTurn,
  backgroundWork,
  onWork,
  pendingCheckpointTurn,
  capturedCheckpoint,
  onSentPaste,
  onLinkPress,
  reportTasks,
  bossNotices,
  counsel,
  data,
  live,
  disablePaging,
  onEarlier,
  loadingEarlier,
  error,
  onRetry,
  onMoreMessage,
  onMoreActivity,
  loadingPayload,
  refreshing,
  initialPosition,
  onSavePosition,
  steerPreviews = [],
  removablePreviews,
  onRemovePreview,
  revealActivityId,
  revealActivityRow,
  revealMessageRow,
  outputFind,
  liveFindLanding,
  workspacePath,
  referencePath,
  landingPath,
  landingDaemon,
  landingCurrent,
  landingCheckout,
  task,
  forking,
  forkNotice,
  forkRecoveryPending,
  forkRecoveryError,
  forkRecoveryBusy,
  forkRecoveryChecking,
  onClearForkRecovery,
  onCheckForkRecovery,
  onComposeMessage,
  onFork,
  rewindEdit,
  onBeginRewind,
  onChangeRewind,
  onCancelRewind,
  onSubmitRewind,
  rewindPending,
  rewindReplacementRecorded,
  onClearRewind,
  onRestoreRewind,
}: {
  greeting?: () => React.ReactElement
  client: WakuClient | null
  turnNavigation?: TurnNavigation
  onTurnPage?: (messageId: string) => void
  onTurnTail?: () => void
  revealLocalAttachments?: boolean
  counsel?: CounselCards
  bossNotices?: BossNotices
  reportTasks?: readonly { id: string; title?: string; auto_title?: string | null; archived_at?: number | null }[]
  onSentPaste?: (paste: SentPaste) => void
  onLinkPress?: (target: string, resolvedReference?: boolean) => void
  onRunCodeBlock?: (command: CustomCommand, code: string, message: Message) => void
  onReviewTurn?: (request: TurnReviewRequest) => void
  backgroundWork?: BackgroundWork | null
  onWork?: (runtimeId: string, item: WorkItem) => void
  pendingCheckpointTurn?: string
  capturedCheckpoint?: CapturedTurnCheckpoint
  data: SavedTranscript
  live?: LiveTranscript
  disablePaging?: boolean
  onEarlier: () => void
  loadingEarlier: boolean
  error: string | null
  onRetry: () => void
  onMoreMessage: (id: string) => void
  onMoreActivity: (
    id: string,
    field: 'arguments' | 'output' | 'detail' | 'reasoning' | 'fileChanges' | 'imageUrls',
  ) => void
  loadingPayload: string | null
  refreshing: boolean
  initialPosition?: TranscriptPosition
  onSavePosition: (position: TranscriptPosition) => void
  steerPreviews?: readonly QueuedMessage[]
  removablePreviews?: ReadonlySet<string>
  onRemovePreview?: (id: string) => Promise<void>
  revealActivityId?: string
  revealActivityRow?: string
  revealMessageRow?: string | null
  outputFind?: OutputFind | null
  liveFindLanding?: { key: string; rowKey: string; activityId?: string } | null
  workspacePath?: string | null
  referencePath?: string | null
  landingPath?: string | null
  landingDaemon?: string
  landingCurrent?: () => boolean
  landingCheckout?: string
  task: AgentSession
  forking: boolean
  forkNotice?: string
  forkRecoveryPending?: boolean
  forkRecoveryError?: boolean
  forkRecoveryBusy?: boolean
  forkRecoveryChecking?: boolean
  onClearForkRecovery?: () => void
  onCheckForkRecovery?: () => void
  onComposeMessage?: (text: string) => void
  onFork?: (turnCount: number, turnId: string, historyGeneration: number) => void
  rewindEdit?: { target: RewindTarget; text: string; busy: boolean; error: string | null }
  onBeginRewind: (target: RewindTarget) => void
  onChangeRewind: (text: string) => void
  onCancelRewind: () => void
  onSubmitRewind: () => void
  rewindPending?: Pick<PendingRewind, 'prompt' | 'phase' | 'attachments'> | null
  rewindReplacementRecorded: boolean
  onClearRewind: () => void
  onRestoreRewind: () => void
}) {
  const surface = useRef<HTMLDivElement | null>(null)
  const [hasSelection, setHasSelection] = useState(false)
  const ownedSelection = useCallback(() => {
    const owner = surface.current
    const selection = annotationSelection()
    if (!owner || !selection || selection.isCollapsed || !selection.anchorNode ||
      !selection.focusNode || !owner.contains(selection.anchorNode) ||
      !owner.contains(selection.focusNode)) return null
    return selection
  }, [])
  const readSelection = useCallback(() => ownedSelection()?.toString() ?? '', [ownedSelection])
  const updateSelection = () => setHasSelection(!!ownedSelection())
  const [previewError, setPreviewError] = useState<string | null>(null)
  const referenceRevision = useSnapshot(composerWorkItemRevision).value
  const locale = useContext(DesktopLanguage)
  const progress = useSnapshot(landingProgress(client, task))
  const landingMessage = progress.message
  const sourceRows = useMemo(() => live ? liveTranscriptRows(live) : transcriptRows(data), [data, live])
  const messageSources = useMemo(() => createMessageSources(client), [client, task.id])
  const reportTargets = useMemo(() => new Set(
    reportTasks?.filter((item) => item.archived_at == null).map((item) => item.id),
  ), [reportTasks])
  const existingLanding = useMemo(() => sourceRows.findLast(row => row.kind === 'message' &&
    row.message.role === 'system' && !row.message.notice && !row.message.turn_id &&
    ['Requesting landing…', '正在请求合入…', '取り込みを申請中…'].includes(row.message.content)), [sourceRows])
  const existingId = existingLanding?.kind === 'message' ? existingLanding.message.id : undefined
  const landingCurrentRef = useRef(landingCurrent)
  landingCurrentRef.current = landingCurrent
  const worktreePath = task.workspace?.kind === 'worktree' && !task.workspace.adoptedBy
    ? task.workspace.path : null
  useEffect(() => {
    if (!client || !worktreePath || !landingDaemon || !landingCurrentRef.current) return
    let stop: (() => void) | undefined
    const unsubscribe = client.subscribeConnectionState(state => {
      if (state !== 'connected') return
      stop?.()
      try {
        stop = resumeLandingProgress(client, task, landingDaemon, localStorage,
          () => !!landingCurrentRef.current?.(), existingId, locale)
      } catch {
        // Storage can be unavailable. The Git panel still exposes the daemon queue.
      }
    })
    return () => { unsubscribe(); stop?.() }
  }, [client, task.id, task.incognito, task.history_generation, worktreePath, landingDaemon, existingId, locale])
  const tailWindow = live?.window ?? (data.kind === 'window' ? data.window : undefined)
  const tailSession = live?.session ?? (data.kind === 'legacy' ? data.session : null)
  const notices = bossNotices?.sessionId === task.id ? bossNotices : undefined
  const failures = useSnapshot(notices?.state ?? emptyBossNotices).items
  useEffect(() => {
    notices?.observe(tailSession, tailWindow)
  }, [notices, tailSession, tailWindow, failures.length])
  const rows = useMemo(() => {
    const result = sourceRows.slice()
    const ids = new Set(result.map((row) => row.key))
    if (landingMessage && ids.has('message-' + landingMessage.id)) {
      const index = result.findIndex(row => row.key === 'message-' + landingMessage.id)
      const row = result[index]
      if (row?.kind === 'message' && row.message.role === 'system' && !row.message.notice)
        result[index] = { ...row, message: landingMessage as import('@waku/client').Message }
    } else if (landingMessage)
      result.push({
        kind: 'message',
        key: 'message-' + landingMessage.id,
        message: landingMessage as import('@waku/client').Message,
        partial: false,
      })
    return withBossNotices(result, failures, tailSession, tailWindow)
  }, [sourceRows, landingMessage, failures, tailSession, tailWindow])
  const folds = useMemo(() => {
    const turns = live?.session.turns ?? (data.kind === 'window' ? data.window.turns : data.session.turns)
    const window = live?.window ?? (data.kind === 'window' ? data.window : undefined)
    return turnFolds(rows, turns, window?.hasMoreAfter ? window.entries.at(-1)?.turnId : null)
  }, [rows, live, data])
  const [openTurns, setOpenTurns] = useState(() => {
    const key = revealActivityRow ?? revealMessageRow ??
      (initialPosition?.kind === 'row' ? initialPosition.key : undefined)
    const owner = key && folds.owners.get(key)
    return new Set(owner ? [owner] : [])
  })
  const tailTurn = (tailSession?.turns ?? tailWindow?.turns)?.at(-1)
  const tailStatus = tailSession?.status ?? task.status
  const hasMoreAfter = !!tailWindow?.hasMoreAfter
  const waitUntil = waitDeadline(live?.compactionWait, tailTurn?.id)
  const activeWork = useMemo(
    () => workingRow(task.id, tailStatus, tailTurn, live?.sandboxSetup, waitUntil),
    [task.id, tailStatus, tailTurn, live?.sandboxSetup, waitUntil],
  )
  const indicator = useWorkingIndicator(task.id, activeWork, hasMoreAfter)
  const tailQueue = tailSession?.queued_messages ?? tailWindow?.queuedMessages ?? task.queued_messages
  const advice = useSnapshot(counsel?.advice.state ?? emptyAdvice).current
  const records = advice?.sessionId === task.id ? advice.recommendations : undefined
  const visibleRows = useMemo(() => spliceAdvice(transcriptTail(
    visibleTranscript(rows, folds, openTurns), tailQueue ?? [], steerPreviews, indicator, hasMoreAfter,
  ), records, tailSession, tailWindow), [rows, folds, openTurns, tailQueue, steerPreviews, indicator, hasMoreAfter, records, tailSession, tailWindow])
  const keys = useMemo(() => visibleRows.map((row) => row.key), [visibleRows])
  const revision = data.kind === 'window' ? data.window.revision : undefined
  const initial = useRef(initialPosition)
  const initialIndex = positionIndex(keys, initial.current, revision)
  const [followTail, setFollowTail] = useState(initialIndex === undefined)
  const list = useRef<VirtualListHandle>(null)
  const [markerView] = useState(markerViewport)
  const [rail] = useState(() => railViewport(initialIndex === undefined))
  const lastTranscriptScroll = useRef(0)
  const restore = useRef<'pending' | 'scrolling' | 'done'>(
    initialIndex === undefined ? 'done' : 'pending',
  )
  const position = useRef<TranscriptPosition>(
    initialIndex === undefined ? { kind: 'tail' } : initial.current!,
  )
  const savePosition = useRef(onSavePosition)
  const frames = useRef(new Map<string, { y: number; height: number }>())
  const mountedRange = useRef({ first: 0, end: 0 })
  const scroll = useRef({ first: 0, y: 0, followingEnd: true })
  const liveTurn = activeWork ? tailTurn?.id : undefined
  const liveStart = useMemo(() => firstLiveTurnRow(visibleRows, liveTurn), [visibleRows, liveTurn])
  savePosition.current = saved => {
    if (saved.kind === 'tail') return onSavePosition(saved)
    const { first, y } = scroll.current
    const tailWhileBusy = watchesLiveTurn(
      liveStart, first, frames.current.get(keys[liveStart] ?? '')?.y, y, rail.height,
    )
    onSavePosition({ ...saved, tailWhileBusy })
  }
  const foldAnchor = useRef<{ key: string; fallback: string; offset: number } | null>(null)
  const landing = usePromptLanding({
    client, task: task.id, rows: visibleRows, keys, tailTurn: tailTurn?.id,
    historical: !!onTurnTail || hasMoreAfter, latest: onTurnTail,
    viewport: rail, frames: frames.current, list,
    follow() {
      foldAnchor.current = null
      restore.current = 'done'
      position.current = { kind: 'tail' }
      scroll.current.followingEnd = rail.tail = true
      setFollowTail(true)
      savePosition.current(position.current)
    },
  })
  const briefings = useTranscriptBriefings(client, task.id, sourceRows, hasMoreAfter)
  const toggleTurn = useCallback((id: string, fallback: string) => {
    const { first, y } = scroll.current
    const key = keys[first] ?? fallback
    foldAnchor.current = { key, fallback, offset: (frames.current.get(key)?.y ?? y) - y }
    landing.interrupt()
    setFollowTail(false)
    setOpenTurns((previous) => {
      const next = new Set(previous)
      if (!next.delete(id)) next.add(id)
      return next
    })
  }, [keys])
  useEffect(() => {
    const anchor = foldAnchor.current
    if (!anchor) return
    foldAnchor.current = null
    const index = keys.indexOf(anchor.key)
    const target = index >= 0 ? index : keys.indexOf(anchor.fallback)
    if (target >= 0) list.current?.scrollToIndex({
      index: target, animated: false, viewOffset: index >= 0 ? anchor.offset : 0,
    })
  }, [keys])
  const previousRevision = useRef(revision)
  const saveTimer = useRef<ReturnType<typeof setTimeout> | null>(null)
  useEffect(() => () => {
    if (saveTimer.current !== null) clearTimeout(saveTimer.current)
    savePosition.current(position.current)
  }, [])
  useEffect(() => {
    if (previousRevision.current !== revision) {
      previousRevision.current = revision
      restore.current = 'done'
      setFollowTail(true)
      const saved = position.current
      const index = positionIndex(keys, saved, revision) ?? -1
      if (saved.kind === 'row' && index >= 0) {
        position.current = { ...saved, revision }
        list.current?.scrollToIndex({ index, animated: false, viewOffset: saved.viewOffset })
      } else {
        position.current = { kind: 'tail' }
        list.current?.scrollToEnd({ animated: false })
      }
    }
  }, [keys, revision])
  useEffect(() => {
    if (
      restore.current === 'pending' &&
      initial.current?.kind === 'row' &&
      !keys.includes(initial.current.key)
    ) {
      restore.current = 'done'
      position.current = { kind: 'tail' }
      setFollowTail(true)
    }
  }, [keys])
  const capture = useCallback(() => {
    const { y, followingEnd } = scroll.current
    const top = measuredViewportTop(keys, frames.current, mountedRange.current, y, scroll.current.first)
    if (top !== undefined) scroll.current.first = rail.first = top
    markerView.update()
    if (restore.current !== 'done' || (top === undefined && !followingEnd)) return
    const first = scroll.current.first
    const next = capturePosition(
      keys,
      first,
      frames.current.get(keys[first] ?? '')?.y,
      y,
      followingEnd,
      revision,
    )
    if (!next) return
    const row = visibleRows[first]
    const entryId = row?.kind === 'message'
      ? (row.localAnchor === undefined ? row.message.id : row.localAnchor ?? undefined)
      : row?.kind === 'activity-group' ? (row.localAnchor === undefined ? row.items[0]?.activity.id : row.localAnchor ?? undefined)
      : row?.kind === 'turn-fold' || row?.kind === 'report' || row?.kind === 'counsel' ? row.entryId : undefined
    position.current = next.kind === 'row' ? { ...next, entryId } : next
    if (saveTimer.current !== null) clearTimeout(saveTimer.current)
    saveTimer.current = setTimeout(() => {
      saveTimer.current = null
      savePosition.current(position.current)
    }, 250)
  }, [keys, revision, visibleRows, rail, markerView])
  const liveFindTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  const returnToBottom = useCallback(() => {
    if (liveFindTimer.current !== undefined) clearTimeout(liveFindTimer.current)
    foldAnchor.current = null
    restore.current = 'done'
    position.current = { kind: 'tail' }
    scroll.current.followingEnd = true
    rail.tail = true
    if (onTurnTail) return onTurnTail()
    setFollowTail(true)
    list.current?.scrollToEnd({ animated: false })
    savePosition.current(position.current)
  }, [onTurnTail, rail])
  const jumpToPrompt = useCallback((index: number) => {
    landing.interrupt()
    setFollowTail(false)
    rail.tail = false
    list.current?.scrollToIndex({ index, animated: false, viewOffset: 0 })
  }, [rail])
  useEffect(() => {
    if (!turnNavigation) return
    const { handle, owner } = turnNavigation
    const binding: NonNullable<typeof handle.current> = {
      owner,
      findStart(matches) {
        return firstTranscriptMatch(matches, visibleRows, sourceRows, folds.owners, scroll.current.first)
      },
      move(direction) {
        if (!list.current || refreshing || loadingEarlier || restore.current !== 'done') return
        const { first, y } = scroll.current
        const top = frames.current.get(keys[first] ?? '')?.y
        const target = turnDestination(direction, visibleRows, sourceRows, tailWindow,
          first, top === undefined ? 0 : y - top)
        if (!target) return
        if (target.kind === 'around') {
          onTurnPage?.(target.messageId)
          return
        }
        if (target.kind === 'tail') return returnToBottom()
        jumpToPrompt(target.index)
      },
    }
    handle.current = binding
    return () => {
      if (handle.current === binding) handle.current = null
    }
  }, [turnNavigation, refreshing, loadingEarlier, keys, visibleRows, sourceRows, folds.owners, tailWindow, onTurnPage, returnToBottom, jumpToPrompt])
  const responseCopies = useMemo(
    () => (live ? liveAssistantCopies(live) : assistantCopies(data)),
    [data, live],
  )
  const markerTurn = !hasMoreAfter && tailTurn?.status === 'completed' &&
    (!task.turns.length || task.turns.at(-1)?.id === tailTurn.id) &&
    !task.incognito && !task.boss_managed && !task.planning ? tailTurn.id : undefined
  const markerIndex = useMemo(() => markerTurn ? visibleRows.findLastIndex(row =>
    row.kind === 'message' && row.message.role === 'assistant' &&
    row.message.turn_id === markerTurn && responseCopies.has(row.message.id),
  ) : -1, [markerTurn, visibleRows, responseCopies])
  const markerKey = keys[markerIndex]
  const markerStore = statusStore(client)
  const verdict = useSnapshot(markerStore)[markerTurn ?? '']
  const markersEnabled = useSnapshot(suggestions.state).markers
  const markerSlot = markersEnabled && markerTurn && verdict?.session === task.id &&
    verdict.generation === (task.history_generation ?? 0) ? markerStore[markerTurn]?.float : undefined
  useLayoutEffect(() => {
    if (!markerSlot || !markerTurn || !markerKey) return
    return markerView.bind(markerTurn, markerSlot, markerIndex, () => ({
      top: scroll.current.y,
      first: scroll.current.first,
      height: rail.height,
      content: rail.content,
      range: mountedRange.current,
      frame: frames.current.get(markerKey),
    }), (index, y) => {
      if (!list.current || restore.current !== 'done' || refreshing || loadingEarlier) return
      landing.interrupt()
      setFollowTail(false)
      scroll.current.followingEnd = rail.tail = false
      if (y === undefined) list.current.scrollToIndex({ index, viewPosition: 1, animated: false })
      else list.current.scrollTo({ y, animated: false })
    })
  }, [markerSlot, markerView, markerTurn, markerIndex, markerKey, rail, refreshing, loadingEarlier])
  const responseForks = useMemo(() => {
    const header =
      live?.session ?? (data.kind === 'legacy' ? data.session : (data.window.sessionHeader ?? null))
    const turns =
      live?.session.turns ?? (data.kind === 'legacy' ? data.session.turns : data.window.turns)
    return forkableTurns(task, header, turns)
  }, [task, data, live])
  const [rewindRefs, setRewindRefs] = useState<ReadonlySet<number> | null>(null)
  const rewindHeader =
    live?.session ?? (data.kind === 'legacy' ? data.session : (data.window.sessionHeader ?? null))
  const rewindTurns =
    live?.session.turns ?? (data.kind === 'legacy' ? data.session.turns : data.window.turns)
  const rewindGeneration = rewindHeader?.history_generation ?? 0
  const rewindTurnCounts = useMemo(() => {
    const displayedTurnIds = new Set(
      rows.flatMap((row) =>
        row.kind === 'message' && row.message.role === 'user' && row.message.turn_id
          ? [row.message.turn_id]
          : [],
      ),
    )
    return rewindTurns
      .filter((turn) => displayedTurnIds.has(turn.id))
      .map((turn) => turn.turn_count)
      .join(',')
  }, [rows, rewindTurns])
  useEffect(() => {
    setRewindRefs(null)
    if (
      !client ||
      !workspacePath ||
      !rewindHeader ||
      !rewindTurnCounts ||
      task.incognito ||
      task.archived_at != null ||
      (task.status !== 'idle' && task.status !== 'failed') ||
      !supportsConversationHistoryEditing(task.provider)
    )
      return
    return watchRewindableTurns(
      client,
      workspacePath,
      task.id,
      rewindTurnCounts.split(',').map(Number),
      setRewindRefs,
    )
  }, [
    client,
    workspacePath,
    task.id,
    task.status,
    task.archived_at,
    task.provider,
    task.incognito,
    rewindGeneration,
    rewindTurnCounts,
    Boolean(rewindHeader),
  ])
  const firstUserInTurn = useMemo(() => {
    const first = new Map<string, string>()
    for (const row of rows)
      if (
        row.kind === 'message' &&
        row.message.role === 'user' &&
        row.message.turn_id &&
        !first.has(row.message.turn_id)
      )
        first.set(row.message.turn_id, row.message.id)
    return first
  }, [rows])
  const lastAssistantInTurn = useMemo(() => {
    const last = new Map<string, string>()
    for (const row of rows) {
      if (row.kind === 'message' && row.message.role === 'assistant' && row.message.turn_id)
        last.set(row.message.turn_id, row.message.id)
    }
    if (data.kind === 'window' && data.window.hasMoreAfter) {
      const finalTurn = data.window.entries.at(-1)?.turnId
      if (finalTurn) last.delete(finalTurn)
    }
    return last
  }, [rows, data])
  const turnReferences = useMemo(() => {
    const messages = live?.session.messages ?? (data.kind === 'legacy'
      ? data.session.messages
      : data.window.entries.flatMap((entry) => entry.data.kind === 'message' ? [entry.data.message] : []))
    const firstPrompt = new Set<string>()
    const references = new Map<string, ReferenceContext>()
    for (const message of messages) {
      if (message.role !== 'user' || !message.turn_id || firstPrompt.has(message.turn_id)) continue
      firstPrompt.add(message.turn_id)
      const context = message.reference_context ?? message.report_trigger?.referenceContext
      if (context) references.set(message.turn_id, context)
    }
    return references
  }, [data, live])
  const linkRequest = useRef(0)
  const { dispatch: commitDispatch } = useCommitOverview()
  const openedCommit = useRef<CommitRequest | null>(null)
  function openCommit(cwd: string, commit: CommitRequest['commit']) {
    if (!client?.connected) return
    const focus = document.activeElement as HTMLElement | null
    const request: CommitRequest = {
      client, cwd, commit, local: revealLocalAttachments,
      restore: () => focus?.focus(),
    }
    openedCommit.current = request
    commitDispatch({ type: 'open', request })
  }
  useEffect(() => () => {
    if (openedCommit.current) commitDispatch({ type: 'close', request: openedCommit.current })
    openedCommit.current = null
  }, [client, task.id, referencePath, workspacePath, commitDispatch])
  const [linkError, setLinkError] = useState<string | null>(null)
  useEffect(() => () => { linkRequest.current++ }, [client, task.id])
  const openLink = useCallback((target: string, turnId?: string | null) => {
    const request = ++linkRequest.current
    setLinkError(null)
    const path = turnId && transcriptReferencePath(target)
    const window = data.kind === 'window' ? data.window : undefined
    const context = turnId ? turnReferences.get(turnId) : undefined
    const startsWithinTurn = window?.hasMoreBefore && window.entries[0]?.turnId === turnId
    if (!turnId || !path || (!context && !startsWithinTurn)) {
      onLinkPress?.(target)
      return
    }
    if (!client?.connected) return
    const current = () => linkRequest.current === request && client.connected
    void (async () => {
      const origin = startsWithinTurn && window
        ? await earlierTranscriptReference(client, window, turnId, current, context)
        : context
      if (!current()) return
      if (!origin) {
        onLinkPress?.(target)
        return
      }
      const resolved = await resolveTranscriptReference(client, origin, target, path)
      if (current()) onLinkPress?.(resolved, true)
    })().catch(() => {
      if (current()) setLinkError('Could not resolve the linked file.')
    })
  }, [client, data, onLinkPress, turnReferences])
  const [expanded, setExpanded] = useState<Set<string>>(
    () =>
      new Set(
        revealActivityId && revealActivityRow
          ? [revealActivityRow, `item-${revealActivityId}`]
          : revealMessageRow
            ? [revealMessageRow]
            : [],
      ),
  )
  // Row virtualization can remount an old result while the user scrolls away.
  // Only an explicit visit should recenter it.
  const outputReveal = useMemo(
    () => ({ done: false }),
    [outputFind?.entryId, outputFind?.active, outputFind?.query, liveFindLanding?.key],
  )
  const lastLiveFindLanding = useRef<{ visit: string; row: string; folded: boolean } | null>(null)
  const liveFindRows = useRef(visibleRows)
  liveFindRows.current = visibleRows
  useEffect(() => () => {
    if (liveFindTimer.current !== undefined) clearTimeout(liveFindTimer.current)
  }, [])
  useEffect(() => {
    if (!live || !liveFindLanding) {
      lastLiveFindLanding.current = null
      if (liveFindTimer.current !== undefined) clearTimeout(liveFindTimer.current)
      liveFindTimer.current = undefined
      return
    }
    // A live hit can become hidden when its turn settles. Reveal it once
    // at that boundary without reopening a fold the user then closes.
    const last = lastLiveFindLanding.current
    if (last?.visit === liveFindLanding.key && (last.folded || !folds.owners.has(last.row))) return
    const findRow = (items: PresentedRow[]) => items.findIndex((row) =>
      liveFindLanding.activityId
        ? row.kind === 'activity-group' &&
          row.items.some(({ activity }) => activity.id === liveFindLanding.activityId)
        : row.key === liveFindLanding.rowKey,
    )
    const index = findRow(rows)
    if (index < 0 || !list.current) return
    const owner = folds.owners.get(rows[index]!.key)
    if (owner) setOpenTurns((previous) => new Set([...previous, owner]))
    lastLiveFindLanding.current = { visit: liveFindLanding.key, row: rows[index]!.key, folded: !!owner }
    if (liveFindLanding.activityId) {
      const activityId = liveFindLanding.activityId
      setExpanded((previous) => new Set([...previous, rows[index]!.key, `item-${activityId}`]))
    } else if (rows[index]?.kind === 'message') {
      const key = rows[index]!.key
      setExpanded((previous) => new Set([...previous, key]))
    }
    landing.interrupt()
    setFollowTail(false)
    if (liveFindTimer.current !== undefined) clearTimeout(liveFindTimer.current)
    liveFindTimer.current = setTimeout(() => {
      liveFindTimer.current = undefined
      if (lastLiveFindLanding.current?.visit !== liveFindLanding.key) return
      const next = findRow(liveFindRows.current)
      if (next >= 0) list.current?.scrollToIndex({ index: next, animated: false, viewOffset: 0 })
    }, 0)
  }, [live, liveFindLanding, rows, folds])
  const attemptedActivityPayloads = useRef(new Set<string>())
  useEffect(() => {
    if (disablePaging || refreshing || loadingPayload !== null) return
    for (const row of visibleRows) {
      if (row.kind !== 'activity-group' || !groupOpen(expanded, row)) continue
      for (const item of row.items) {
        if (!itemOpen(expanded, row, item)) continue
        const { activity, payloads } = item
        for (const field of ['fileChanges', 'imageUrls'] as const) {
          if (field === 'fileChanges' && activity.file_changes?.length) continue
          const descriptor = payloads.find((item) => item.field === field)
          if (!descriptor?.available || descriptor.truncated) continue
          const key = `${activity.id}:${field}:${descriptor.revision}`
          if (attemptedActivityPayloads.current.has(key)) continue
          attemptedActivityPayloads.current.add(key)
          onMoreActivity(activity.id, field)
          return
        }
      }
    }
  }, [visibleRows, expanded, disablePaging, refreshing, loadingPayload, onMoreActivity])
  const renderRow = useCallback(
    (row: PresentedRow) => {
      if (row.kind === 'counsel') return counsel ? (
        <CounselCard cards={counsel} session={task.id} record={row.record} tasks={reportTasks} />
      ) : null
      if (row.kind === 'report') {
        const key = 'report-' + row.reports[0]!.eventId
        const open = expanded.has(key)
        return <ReportMarker row={row} open={open} first={row.first}
          toggle={() => setExpanded((previous) => setDisclosure(previous, key, !open))}
          available={reportTargets} visit={onLinkPress} />
      }
      if (row.kind === 'working') return <WorkingIndicator row={row} />
      if (row.kind === 'turn-fold')
        return (
          <div className="transcript-activity">
            <TurnFoldHeader
              open={openTurns.has(row.turn.id)}
              onToggle={() => toggleTurn(row.turn.id, row.key)}
            >
              {foldLabel(row.turn)}
            </TurnFoldHeader>
          </div>
        )
      if (row.kind === 'activity-group') {
        const isGroupOpen = groupOpen(expanded, row)
        return (
          <div className={`transcript-activity ${styles.activityGroup}`}>
            <ActivityGroupHeader
              open={isGroupOpen}
              onToggle={() => setExpanded((previous) => setDisclosure(previous, row.key, !isGroupOpen))}
            >
              {activityHeaderTitle(
                row.items.map((item) => item.activity),
                !!row.live,
              )}
            </ActivityGroupHeader>
            {isGroupOpen && (
              <div className={styles.activityItems}>
                {row.items.map((item) => {
                  const { activity, payloads } = item
                  const itemKey = `item-${activity.id}`
                  const detailPath = client && activityDetailPath(referencePath ?? workspacePath, activity)
                  const sections = activityDisclosureSections(activity)
                  const reasoningPayload = payloads.find((item) => item.field === 'reasoning')
                  const expandable = hasActivityDetail(item, sections.length)
                  const isOpen = expandable && itemOpen(expanded, row, item)
                  return (
                    <div key={activity.id} className={styles.activityItem}>
                      <ActivityHeader
                        activity={activity}
                        linked={!!detailPath}
                        expandable={expandable}
                        open={isOpen}
                        onToggle={() => {
                          if (isOpen) {
                            for (const descriptor of payloads) {
                              if (
                                descriptor.field === 'fileChanges' ||
                                descriptor.field === 'imageUrls'
                              )
                                attemptedActivityPayloads.current.delete(
                                  `${activity.id}:${descriptor.field}:${descriptor.revision}`,
                                )
                            }
                          }
                          setExpanded((previous) => setDisclosure(previous, itemKey, !isOpen))
                        }}
                      >
                        {detailPath && (
                          <ReviewFileLink
                            file={{ path: detailPath, label: activityRowDetail(activity) || detailPath }}
                          />
                        )}
                        {activity.kind === 'fileChange' && (
                          <ActivityFileActions
                            activity={activity}
                            root={referencePath ?? workspacePath}
                            open={onLinkPress}
                          />
                        )}
                        {activity.source_id && backgroundWork?.taskId === task.id && onWork && (
                          <ActivityWorkBadge work={backgroundWork} sourceId={activity.source_id} open={onWork} />
                        )}
                      </ActivityHeader>
                      {isOpen && (
                        <div>
                          {activity.reasoning?.content && (
                            <ActivityReasoning
                              source={activity.reasoning.content}
                              live={row.liveReasoningId === activity.id}
                              onLinkPress={onLinkPress && ((target) => openLink(target))}
                            />
                          )}
                          {!activity.reasoning &&
                            reasoningPayload &&
                            (reasoningPayload.available && !reasoningPayload.truncated ? (
                              <button
                                className="retry-button"
                                type="button"
                                disabled={disablePaging || refreshing || loadingPayload !== null}
                                onClick={() => onMoreActivity(activity.id, 'reasoning')}
                              >
                                {loadingPayload === activity.id ? 'Loading…' : 'Load reasoning'}
                              </button>
                            ) : (
                              <div>Reasoning is unavailable.</div>
                            ))}
                          {!!activity.file_changes?.length && (
                            <ActivityDiff
                              changes={activity.file_changes}
                              root={referencePath ?? workspacePath}
                              open={onLinkPress}
                            />
                          )}
                          {!activity.reasoning && (!!sections.length || !!activity.image_urls?.length) && (
                            <ActivityDetails>
                              {sections.map((section) => (
                                <ActivitySection
                                  key={section.kind}
                                  section={section}
                                  command={activity.kind === 'command'}
                                  live={!activity.complete && outputFind?.entryId !== activity.id}
                                >
                                  {section.kind === 'output' && outputFind?.entryId === activity.id ? (
                                    <MatchedOutput
                                      raw={activity.output ?? ''}
                                      content={section.content}
                                      find={outputFind}
                                      reveal={outputReveal}
                                    />
                                  ) : null}
                                </ActivitySection>
                              ))}
                              {activity.image_urls?.map((source, index) => (
                                <ActivityImage key={index} client={client} source={source} />
                              ))}
                            </ActivityDetails>
                          )}
                          {payloads
                            .filter(
                              (payload) =>
                                payload.field === 'arguments' ||
                                payload.field === 'output' ||
                                payload.field === 'detail',
                            )
                            .map((payload) => {
                              const field = payload.field as 'arguments' | 'output' | 'detail'
                              const remaining = utf8Length(activity[field] ?? '') < payload.bytes
                              if (!payload.available)
                                return <div key={field}>{field} is unavailable.</div>
                              if (!remaining) return null
                              return (
                                <button
                                  className="retry-button"
                                  type="button"
                                  key={field}
                                  disabled={disablePaging || refreshing || loadingPayload !== null}
                                  onClick={() => onMoreActivity(activity.id, field)}
                                >
                                  {loadingPayload === activity.id ? 'Loading…' : `Load ${field}`}
                                </button>
                              )
                            })}
                        </div>
                      )}
                    </div>
                  )
                })}
              </div>
            )}
          </div>
        )
      }
      if (row.kind === 'reasoning') return <div className="transcript-activity">{row.content}</div>
      if (row.message === landingMessage && !row.message.notice)
        return (
          <div className="transcript-status" role="status">
            {row.message.content}
            {progress.cancel && (
              <button type="button" className="retry-button" onClick={progress.cancel}>
                {desktopText(locale, 'git_panel.land_cancel_queued')}
              </button>
            )}
          </div>
        )
      if (row.message.notice?.type === 'landed')
        return (
          <LandedNotice
            taskId={task.id}
            onCommit={openCommit}
            notice={row.message.notice}
            client={client}
            cwd={landingPath ?? workspacePath ?? null}
            current={landingCurrent}
            checkout={landingCheckout}
            expanded={expanded.has(`landed-${row.message.id}`)}
            showAll={expanded.has(`landed-all-${row.message.id}`)}
            onExpandedChange={(value) =>
              setExpanded((previous) => {
                const next = new Set(previous)
                if (value) next.add(`landed-${row.message.id}`)
                else next.delete(`landed-${row.message.id}`)
                return next
              })
            }
            onShowAllChange={(value) =>
              setExpanded((previous) => {
                const next = new Set(previous)
                if (value) next.add(`landed-all-${row.message.id}`)
                else next.delete(`landed-all-${row.message.id}`)
                return next
              })
            }
          />
        )
      const notice = noticeLayout(row.message)
      const edit = rewindEdit?.target.messageId === row.message.id ? rewindEdit : undefined
      // Only project the edit into this bubble. The daemon still owns the original
      // message until it confirms the rewind and the replacement submission.
      const replacement = edit?.busy ? edit.text.trim() : undefined
      const content = replacement ?? atomVisibleText(displayMessage(row.message, row.partial).text)
      const pasteMessage = onSentPaste && row.message.role === 'user' && row.message.atoms?.length &&
        replacement === undefined && !row.partial && row.payload?.available !== false && !row.payload?.truncated
        ? row.message : undefined
      const rewindTurn = row.message.turn_id
        ? rewindTurns.find((turn) => turn.id === row.message.turn_id)
        : undefined
      const copyText = !row.message.streaming &&
        ((canCopyMessage(row.message, row.partial) &&
          row.payload?.available !== false && !row.payload?.truncated) ||
          responseCopies.has(row.message.id))
        ? replacement ?? responseCopies.get(row.message.id) ?? messageCopyText(row.message)
        : undefined
      const reply = briefings ? briefingReply(row) : null
      const turnId = row.message.turn_id
      const beginRewind = !rewindEdit && row.message.role === 'user' && turnId &&
        !row.partial && firstUserInTurn.get(turnId) === row.message.id &&
        rewindTurn && rewindRefs?.has(rewindTurn.turn_count) && rewindHeader && workspacePath &&
        (task.status === 'idle' || task.status === 'failed')
        ? () => onBeginRewind({
            taskId: task.id,
            messageId: row.message.id,
            turnId: rewindTurn.id,
            turnCount: rewindTurn.turn_count,
            historyGeneration: rewindGeneration,
            cwd: workspacePath,
          })
        : undefined
      const forkCount = turnId ? responseForks.get(turnId) : undefined
      const fork = row.message.role === 'assistant' && turnId && responseCopies.has(row.message.id) &&
        onFork && forkCount !== undefined && rewindHeader
        ? () => {
            if (!forking) onFork(forkCount, turnId, rewindGeneration)
          }
        : undefined
      const reviewCwd = referencePath ?? workspacePath
      const checkpoint = rewindTurn?.checkpoint ?? (
        capturedCheckpoint && rewindTurn && capturedCheckpoint.turnId === rewindTurn.id &&
        capturedCheckpoint.checkpoint.turn_count === rewindTurn.turn_count &&
        capturedCheckpoint.historyGeneration === rewindGeneration && capturedCheckpoint.cwd === reviewCwd
          ? capturedCheckpoint.checkpoint : undefined
      )
      const attachments = !!row.message.attachments?.length && (
        <div className={styles.attachments}>
          {row.message.attachments.map((attachment, index) => (
            attachment.pasted_text_preview != null ? (
              <PastedTextAttachment
                key={`${attachment.path}-${index}`}
                client={client}
                attachment={attachment}
                canReveal={revealLocalAttachments}
              />
            ) : (
              <AttachmentContextMenu
                key={`${attachment.path}-${index}`}
                path={attachment.path}
                canReveal={revealLocalAttachments && !!client?.connected}
              >
                <span className={`${styles.attachment} ${attachment.is_image ? styles.imageAttachment : ''}`}>
                  <AttachmentPreview client={client} attachment={attachment} transcript />
                  {!attachment.is_image && attachment.name}
                </span>
              </AttachmentContextMenu>
            )
          ))}
        </div>
      )
      return (
        <div
          data-testid="transcript-message"
          data-annotation-message={row.message.role === 'assistant' ? row.message.id : undefined}
          className={`transcript-row transcript-row-${row.message.role} ${footer.row}`}
        >
          {row.message.role === 'user' && (row.message.sent_by_task ||
            (!row.partial && (row.message.display_content ?? row.message.content).startsWith(autoPromptPrefix))) && (
            <MessageSource
              sources={messageSources}
              sender={row.message.sent_by_task}
              content={row.partial ? '' : row.message.display_content ?? row.message.content}
              visit={row.message.sent_by_task && reportTargets.has(row.message.sent_by_task) ? onLinkPress : undefined}
            />
          )}
          {row.message.role === 'user' && attachments}
          {edit && !edit.busy ? (
            <RewindEditor
              text={edit.text}
              hasAttachments={!!row.message.attachments?.length}
              busy={Boolean(rewindPending)}
              error={rewindPending ? null : edit.error}
              onChange={onChangeRewind}
              onCancel={onCancelRewind}
              onSubmit={onSubmitRewind}
            />
          ) : notice ? (
            <MessageMenu
              selection={hasSelection ? readSelection : undefined}
              assistant={row.message.role === 'assistant'}
              text={row.partial ? undefined : content}
              onFork={fork}
              forking={forking}
            >
              <StatusNotice {...notice} content={content} provider={task.provider} open={onLinkPress} />
            </MessageMenu>
          ) : row.message.role !== 'user' || content.trim() ? (
            <MessageMenu
              selection={hasSelection ? readSelection : undefined}
              assistant={row.message.role === 'assistant'}
              text={copyText}
              onCompose={row.message.role === 'user' && !rewindEdit ? onComposeMessage : undefined}
              onRewind={beginRewind}
              onFork={fork}
              forking={forking}
            >
              <MessageBubble
                menuEnabled={!!copyText || !!beginRewind || !!fork}
                user={row.message.role === 'user'}
                source={content}
                expanded={expanded.has(row.key)}
                onExpand={() => setExpanded((previous) => new Set([...previous, row.key]))}
              >
                <TranscriptMarkdown
                  source={content}
                  pasteMessage={pasteMessage}
                  onSentPaste={onSentPaste}
                  run={onRunCodeBlock && ((command, code) => onRunCodeBlock(command, code, row.message))}
                  commitClient={row.message.role === 'assistant' || row.message.notice ? client ?? undefined : undefined}
                  commitCwd={referencePath ?? workspacePath ?? undefined}
                  commitContext={row.message.turn_id ? turnReferences.get(row.message.turn_id) : undefined}
                  commitWindow={data.kind === 'window' && data.window.hasMoreBefore &&
                      row.message.turn_id && data.window.entries[0]?.turnId === row.message.turn_id
                    ? data.window : undefined}
                  commitTurnId={row.message.turn_id ?? undefined}
                  onCommit={openCommit}
                  onLinkPress={onLinkPress && ((target) => {
                    openLink(target, row.message.role === 'assistant' ? row.message.turn_id : undefined)
                  })}
                />
              </MessageBubble>
            </MessageMenu>
          ) : null}
          {row.message.role !== 'user' && attachments}
          {removablePreviews?.has(row.message.id) && onRemovePreview && (
            <button
              type="button"
              className="retry-button"
              onClick={() => {
                setPreviewError(null)
                void onRemovePreview(row.message.id).catch((cause) =>
                  setPreviewError(
                    cause instanceof Error ? cause.message : 'Could not remove follow-up.',
                  ),
                )
              }}
            >
              Remove
            </button>
          )}
          {removablePreviews?.has(row.message.id) && previewError && (
            <div role="alert">{previewError}</div>
          )}
          <StatusFooter client={client} task={task}
            measurement={row.key === markerKey ? { index: markerIndex, viewport: markerView } : undefined}
            turn={row.message.role === 'assistant' && responseCopies.has(row.message.id) ? turnId : null}>
            {row.message.role === 'user' && (
              <WorkItemReferenceChips client={client} cwd={referencePath ?? workspacePath} content={content} />
            )}
            {(copyText !== undefined || beginRewind || fork) && !notice && (
              <MessageFooter message={row.message} completedAt={rewindTurn?.completed_at}>
                {briefings && reply ? (
                  <BriefingFooter controller={briefings.controller} scope={briefings.scope} reply={reply}>
                    {copyText !== undefined && <CopyMessage content={copyText} />}
                  </BriefingFooter>
                ) : copyText !== undefined && <CopyMessage content={copyText} />}
                {beginRewind && (
                  <Tooltip.Root>
                    <Tooltip.Trigger
                      className={styles.copyButton()}
                      aria-label="Revert to here"
                      onClick={beginRewind}
                    >
                      <svg
                        width="14"
                        height="14"
                        viewBox="0 0 14 14"
                        fill="none"
                        stroke="currentColor"
                        strokeWidth="1.2"
                        strokeLinecap="round"
                        aria-hidden="true"
                      >
                        <g transform="translate(1.7999 1.7996)">
                          <path d="M9.9707 2.5025a1.466 1.466 0 0 0-2.0728-2.0733L.9578 7.3708a1 1 0 0 0-.26.4316L.0109 10.0655a.26.26 0 0 0 .3299.3235l2.2577-.6864a1 1 0 0 0 .4322-.2585z" />
                          <path d="m6.7601 1.5602 2.0801 2.0801" />
                        </g>
                      </svg>
                    </Tooltip.Trigger>
                    <Tooltip.Popup className={styles.tooltip} side="bottom" sideOffset={6}>
                      Revert to here
                    </Tooltip.Popup>
                  </Tooltip.Root>
                )}
                {fork && (
                  <CopyButton
                    type="button"
                    aria-label="Fork from response"
                    disabled={forking}
                    onClick={fork}
                  >
                    <svg
                      viewBox="0 0 24 24"
                      fill="none"
                      stroke="currentColor"
                      strokeWidth="2"
                      strokeLinecap="round"
                      strokeLinejoin="round"
                      aria-hidden="true"
                    >
                      <path d="M2 12h9L21 2" />
                      <path d="M13 2h8v8" />
                      <path d="m13 14 8 8" />
                      <path d="M13 22h8v-8" />
                    </svg>
                  </CopyButton>
                )}
              </MessageFooter>
            )}
          </StatusFooter>
          {row.partial &&
            (row.payload?.available ? (
              <button
                className="retry-button"
                type="button"
                disabled={disablePaging || refreshing || loadingPayload !== null}
                onClick={() => onMoreMessage(row.message.id)}
              >
                {loadingPayload === row.message.id ? 'Loading…' : 'Load more'}
              </button>
            ) : (
              <div className="transcript-activity">More message content is unavailable.</div>
            ))}
          {onReviewTurn && client && reviewCwd && rewindTurn && rewindTurn.turn_count > 0 &&
            checkpoint?.status === 'ready' && checkpoint.files.length > 0 &&
            lastAssistantInTurn.get(rewindTurn.id) === row.message.id && (
              <TranscriptTurnChanges checkpoint={checkpoint} client={client} cwd={reviewCwd}
                lastScroll={lastTranscriptScroll}
                taskId={task.id} turnId={rewindTurn.id} turnCount={rewindTurn.turn_count} open={(path) => {
                onReviewTurn({
                  id: crypto.randomUUID(), client, cwd: reviewCwd, path,
                  source: { lastTurn: { session_id: task.id, turn_id: rewindTurn.id, turn_count: rewindTurn.turn_count } },
                })
              }} />
            )}
          {pendingCheckpointTurn && checkpoint?.status !== 'ready' &&
            lastAssistantInTurn.get(pendingCheckpointTurn) === row.message.id && <TranscriptTurnChangesPending />}
        </div>
      )
    },
    [
      expanded,
      reportTargets,
      reportTasks,
      counsel,
      messageSources,
      openTurns,
      task.provider,
      toggleTurn,
      landingMessage,
      locale,
      progress,
      client,
      workspacePath,
      referencePath,
      commitDispatch,
      revealLocalAttachments,
      turnReferences,
      referenceRevision,
      landingPath,
      landingCurrent,
      landingCheckout,
      onMoreMessage,
      onMoreActivity,
      loadingPayload,
      outputFind,
      outputReveal,
      briefings,
      responseCopies,
      markerKey,
      markerIndex,
      markerView,
      hasSelection,
      readSelection,
      responseForks,
      data,
      live,
      forking,
      onComposeMessage,
      onFork,
      rewindEdit,
      rewindPending,
      onBeginRewind,
      onChangeRewind,
      onCancelRewind,
      onSubmitRewind,
      rewindTurns,
      rewindRefs,
      rewindHeader,
      rewindGeneration,
      firstUserInTurn,
      lastAssistantInTurn,
      task,
      refreshing,
      disablePaging,
      removablePreviews,
      onRemovePreview,
      onSentPaste,
      onLinkPress,
      onRunCodeBlock,
      onReviewTurn,
      backgroundWork,
      onWork,
      pendingCheckpointTurn,
      capturedCheckpoint,
      openLink,
      previewError,
    ],
  )
  const hasEarlier = data.kind === 'window' && data.window.hasMoreBefore
  const transcript = (
    <div
      ref={surface}
      className="transcript-surface"
      data-annotation-transcript
      tabIndex={-1}
      onPointerUp={updateSelection}
      onKeyUp={updateSelection}
      onPointerDown={(event) => {
        if (event.button === 2) updateSelection()
      }}
    >
      {linkError && <div role="alert">{linkError}</div>}
      {rewindPending && !rewindEdit?.busy && (
        <div className="transcript-status" role="alert">
          {rewindRecoveryNotice(rewindPending.phase, rewindEdit?.error)}{' '}
          Check the task and workspace before retrying.
          {rewindReplacementRecorded &&
            ' The replacement is recorded in the transcript; provider delivery may still be uncertain.'}
          {rewindPending.attachments.length > 0 &&
            ' The saved edit includes attachments; clearing this notice discards their recovery record.'}
          <CopyRewindPrompt key={rewindPending.prompt} prompt={rewindPending.prompt} />
          <button type="button" className="retry-button" onClick={onRestoreRewind}>
            Restore edit to composer
          </button>
          <button type="button" className="retry-button" onClick={onClearRewind}>
            I checked the task
          </button>
        </div>
      )}
      {forkNotice && (
        <div className="transcript-status" role="status">
          {forkNotice}
        </div>
      )}
      {forkRecoveryPending && (
        <div className="transcript-status" role="alert">
          The fork may have completed or may still be running. Check the task list before trying again.
          {onCheckForkRecovery && (
            <button
              type="button"
              className="retry-button"
              disabled={forkRecoveryBusy || forkRecoveryChecking}
              onClick={onCheckForkRecovery}
            >
              {forkRecoveryChecking ? 'Checking…' : 'Check for fork'}
            </button>
          )}
          <button
            type="button"
            className="retry-button"
            disabled={forkRecoveryBusy || forkRecoveryChecking}
            onClick={onClearForkRecovery}
          >
            I checked the task list
          </button>
        </div>
      )}
      {forkRecoveryError && (
        <div className="transcript-status" role="alert">
          Fork recovery is unavailable. Trying again when storage is available.
        </div>
      )}
      {(error || refreshing) && (
        <div className="transcript-status" role="status">
          <span>{error ?? 'Refreshing task…'}</span>
          {error && (
            <button className="retry-button" type="button" onClick={onRetry}>
              Retry
            </button>
          )}
        </div>
      )}
      <div className={railStyles.viewport}>
        <VirtualList
          ref={list}
          onViewportLayout={({ width, height }) => {
            rail.width = width
            rail.height = height
            landing.remeasure()
            markerView.update()
          }}
          onContentLayout={({ height }) => {
            rail.content = height
            markerView.update()
          }}
          footer={landing.space > 0 ? <div aria-hidden style={{ height: landing.space }} /> : null}
          items={visibleRows}
          itemKey={(row) => row.key}
          renderItem={renderRow}
          estimatedRowHeight={80}
          initialIndex={initialIndex}
          followEnd={followTail && transcriptFollowEnd}
          onRange={({ first, end }) => {
            mountedRange.current = { first, end }
            capture()
          }}
          onRowFrame={(index, frame) => {
            const key = keys[index]
            if (!key) return
            frames.current.set(key, { y: frame.y, height: frame.height })
            landing.remeasure()
            if (
              restore.current === 'pending' &&
              initial.current?.kind === 'row' &&
              key === initial.current.key &&
              list.current
            ) {
              restore.current = 'scrolling'
              list.current.scrollToIndex({
                index,
                animated: false,
                viewOffset: initial.current.viewOffset,
              })
            } else capture()
          }}
          onScroll={(event) => {
            if (event.phase !== 'scroll') return
            if (event.userInitiated) {
              landing.interrupt()
              markerView.cancelReveal()
            }
            lastTranscriptScroll.current = Date.now()
            if (restore.current === 'scrolling') restore.current = 'done'
            const atEnd = event.content.height - event.viewport.height - event.offset.y <=
              transcriptFollowEnd.threshold
            const resume = !followTail && event.userInitiated && atEnd
            if (resume) setFollowTail(true)
            scroll.current.y = rail.offset = event.offset.y
            scroll.current.followingEnd = rail.tail = event.followingEnd || resume
            capture()
          }}
          style={{ flex: 1, minHeight: 0 }}
          header={
            hasEarlier ? (
              <button
                className="retry-button"
                type="button"
                onClick={onEarlier}
                disabled={disablePaging || refreshing || loadingEarlier}
              >
                {loadingEarlier ? 'Loading…' : 'Load earlier messages'}
              </button>
            ) : null
          }
          empty={
            greeting && !visibleRows.length && !onTurnTail && !error && !refreshing &&
            !rewindPending && !forkRecoveryPending && !forkRecoveryError &&
            emptyTaskGreeting(task, data, live?.session)
              ? greeting()
              : refreshing ? null : <div className="empty-state">No messages yet</div>
          }
        />
        <FloatingStatus client={client} task={task} turn={markerTurn} />
        <TranscriptBottom viewport={rail} historical={!!onTurnTail} onReturn={returnToBottom} />
        {turnNavigation && (
          <TranscriptRail
            viewport={rail}
            rows={visibleRows}
            messages={tailSession?.messages}
            page={tailWindow}
            turns={tailSession?.turns ?? tailWindow?.turns ?? []}
            activate={turn => {
              if (refreshing || loadingEarlier || restore.current !== 'done') return
              if (turn.row === undefined) onTurnPage?.(turn.id)
              else if (keys[turn.row] === 'message-' + turn.id) jumpToPrompt(turn.row)
            }}
          />
        )}
      </div>
    </div>
  )
  return client ? (
    <CheckoutLinks
      client={client}
      root={referencePath ?? workspacePath ?? null}
      local={revealLocalAttachments}
      deferApps
    >
      {transcript}
    </CheckoutLinks>
  ) : transcript
}


function MatchedOutput({ raw, content, find, reveal }: {
  raw: string
  content: string
  find: OutputFind
  reveal: { done: boolean }
}) {
  const active = useRef<HTMLSpanElement>(null)
  const ranges = useMemo(() => outputFindRanges(raw, find), [raw, find])
  const selected = ranges.find((range) => range.active)
  useEffect(() => {
    if (!selected || reveal.done) return
    // Wait for the virtual list to position the containing group first.
    let frame: number | undefined
    const timer = setTimeout(() => {
      frame = requestAnimationFrame(() => {
        if (!active.current || reveal.done) return
        active.current.scrollIntoView({ block: 'center', inline: 'nearest' })
        reveal.done = true
      })
    }, 0)
    return () => {
      clearTimeout(timer)
      if (frame !== undefined) cancelAnimationFrame(frame)
    }
  }, [selected?.start, selected?.end, reveal])
  const parts = []
  let cursor = 0
  for (const range of ranges) {
    parts.push(content.slice(cursor, range.start))
    parts.push(
      <span
        key={range.start}
        ref={range.active ? active : undefined}
        className={range.active ? styles.activeMatch : styles.match}
      >
        {content.slice(range.start, range.end)}
      </span>,
    )
    cursor = range.end
  }
  parts.push(content.slice(cursor))
  return <>{parts}</>
}

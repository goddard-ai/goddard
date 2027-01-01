import { remoteDraftOwner } from './remote-draft-owner'
import { useEmployeePreviews } from './employee-preview'
import { ModelOptions } from './model-options'
import type { WorkItem } from './background-work'
import { TaskEnvironment } from './task-environment'
import { TaskChangeButton } from './task-change-button'
import home from './desktop-home.style'
import { remoteTaskVisit } from './remote-palette'
import { DesktopLanguage, desktopText } from './desktop-language'
import { landCandidate } from './land-suggestion'
import type { TaskPanel } from './task-panel'
import type { TaskReviewRequest } from './workspace-review-data'
import { One } from 'one'
import { transcriptFileLink, type TranscriptFileLink } from './transcript-file-link'
import { transcriptTaskLink } from './transcript-task-link'
import { ArchivedEmployeeBadge } from './archived-employee-badge'
import { RemoteRewindTranscript } from './remote-rewind-transcript'
import { RemoteSessionComposer } from './remote-submission-recovery'
import { isProjectlessPath } from './projectless'
import { TaskLoadingMark } from './task-loading-mark'
import { NewTaskGreeting } from './new-task-greeting'
import { RemoteDraftComposer } from './remote-draft-composer'
import type { DraftDirectory } from './saved-drafts'
import { composerGoal } from './goal-command'
import type { CompactTarget } from './compact-context'
import { watchTaskRead } from './task-read.macos'
import { CheckpointAlert, useTranscriptCheckpoint } from './checkpoint-alert'
import { missingTranscriptEntry, resumeAtLiveTail, transcriptPositionEntryId, type TranscriptPosition } from './transcript-position'
import { readTranscriptPositions, rememberTranscriptPosition, writeTranscriptPositions } from './transcript-position-storage'
import { desktopTaskCanRestore } from './desktop-task-selection'
import {
  PersistedRemoteTerminalDock,
  isPrivateRemoteDock,
  RemoteTerminalToggle,
  type RemoteTerminalProps,
} from './remote-terminal-dock'
import { forgetRemoteDock, remoteDockMoveOnVisit, type RemoteTerminalMove, type RemoteTerminalLocation } from './remote-terminal-move'
import { remoteDock } from './remote-terminals'
import { FpsCounter } from './fps-counter'
import { TaskPanelToggles } from './git-panel-toggle'
import { useRemoteGit } from './remote-git-panel'
import type {
  AgentSession,
  PendingPermission,
  PendingUserInput,
  QueuedMessage,
  WakuClient,
} from '@waku/client'
import { subscribe, useSnapshot } from 'onyxia/valtio'
import { useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react'
import { TranscriptTop, PermissionCard, UserInputCard } from './attention-card'
import type { LiveTranscript } from './live-transcript'
import type { RemoteWorkspace } from './remote-workspace-mount'
import type { SavedTranscript } from './transcript-data'
import type { RemoteQueue } from './remote-follow-ups'
import { TaskFollowUps } from './task-follow-ups'
import { transcriptQueue } from './transcript-queue'
import { TranscriptAnnotationOffer } from './annotation-offer'
import { Composer, type ComposerPromptHandle } from './composer'
import { pickMacAttachments } from './attachment-picker.macos'
import { remoteComposerActions, remoteDraftStore } from './remote-composer'
import { remoteQueueJournal } from './remote-queue-journal'
import type { OutputFind } from './transcript-output-find'
import { TranscriptFind } from './transcript-find'
import { remoteFinderEditorOwner, type RemoteDraftFinder } from './remote-file-finder'
import { transcriptLanding } from './transcript-landing'
import { createTranscriptStore } from './transcript-store'
import { TranscriptView } from './transcript-view'
import { useRemoteTreeScope } from './workspace-tree-persistence'
import { remoteGitPushAllowed, useRemoteGitOwner } from './remote-git-owner'
import { useForkRecovery } from './use-fork-recovery'
import styles from './desktop-home.style'
import type { OpenPastedTextPanel } from './pasted-text-attachment'

export function useRemoteSelection(workspace: RemoteWorkspace | null) {
  const state = workspace?.catalogs.selection.state
  return useSyncExternalStore(
    (change) => (state ? subscribe(state, change) : () => {}),
    () =>
      state?.draftProjectId
        ? JSON.stringify([state.hostId, 'new', state.draftProjectId])
        : state?.sessionId
          ? JSON.stringify([state.hostId, state.sessionId])
          : null,
  )
}

export function RemoteTranscript({
  enterSteers,
  counsel,
  counselCards,
  openCounsel,
  openSideChat,
  clearChat,
  managedHeader,
  bossProjectId,
  employeeRoute,
  bossLifecycle,
  bossNotices,
  chatIntro,
  projectName,
  turnNavigation,
  workspaceTarget,
  workspacePreferences,
  workspace,
  readDelay,
  panel,
  togglePanel,
  focusComposer,
  promptHandle,
  dictation,
  composerKeys,
  onSubmittedPrompt,
  compact,
  onLand,
  body,
  findRequest,
  findInput,
  moveMatch,
  closeFind,
  resetFind,
  onFinderDraft,
  openRemoteTask,
  onWorkspaceFileLink,
  pullControl,
  onEnvironmentCommit,
  onWork,
  onReview,
  positionNamespace,
  pasteSubmitWords = null,
  capturePasteAdvance,
  openPastedTextPanel,
  onTerminalMove,
  recoverSavedTerminals,
  ...terminal
}: RemoteTerminalProps & {
  recoverSavedTerminals?: (location: RemoteTerminalLocation) => void
  onTerminalMove: (move: RemoteTerminalMove) => void
  enterSteers: boolean
  counsel?: boolean
  counselCards?: React.ComponentProps<typeof TranscriptView>['counsel']
  managedHeader?: React.ReactNode
  bossProjectId?: string
  employeeRoute?: React.ComponentProps<typeof Composer>['employeeRoute']
  bossLifecycle?: React.ReactNode
  bossNotices?: React.ComponentProps<typeof TranscriptView>['bossNotices']
  chatIntro?: React.ReactNode
  clearChat?: import('./managed-chats').ClearChat
  openSideChat?: (task: AgentSession, prompt: string | null, current: () => boolean) => Promise<void>
  openCounsel?: () => Promise<boolean | undefined>
  projectName: (projectId: string, hostId?: string) => string | undefined
  turnNavigation: React.ComponentProps<typeof TranscriptView>['turnNavigation']
  workspaceTarget?: React.ComponentProps<typeof Composer>['workspaceTarget']
  workspacePreferences: import('./workspace-picker').WorkspacePreferences
  workspace: RemoteWorkspace
  readDelay: number
  panel: TaskPanel | null
  togglePanel: (panel: TaskPanel) => void
  compact: CompactTarget | null
  onLand: (task: AgentSession, client: WakuClient) => void
  focusComposer: React.RefObject<(() => void) | null>
  promptHandle?: React.RefObject<ComposerPromptHandle | null>
  dictation?: React.ComponentProps<typeof Composer>['dictation']
  composerKeys?: React.ComponentProps<typeof Composer>['composerKeys']
  onSubmittedPrompt?: React.ComponentProps<typeof Composer>['onSubmittedPrompt']
  body: React.RefObject<HTMLDivElement | null>
  findRequest: { initialQuery: string; revision: number } | null
  moveMatch: React.RefObject<((delta: 1 | -1) => void) | null>
  findInput: React.RefObject<HTMLInputElement | null>
  closeFind: () => void
  resetFind: () => void
  positionNamespace: string | null
  openRemoteTask: (target: ReturnType<typeof remoteTaskVisit>, messageId?: string) => Promise<boolean>
  onWorkspaceFileLink: (file: TranscriptFileLink) => void
  pullControl?: import('react').ReactNode
  onWork(runtimeId:string,item:WorkItem):void
  onEnvironmentCommit(checkout: string, taskId: string): void
  onReview: (request: TaskReviewRequest) => void
  onFinderDraft: (draft: RemoteDraftFinder | null) => void
  pasteSubmitWords?: string | null
  capturePasteAdvance?: () => () => void
  openPastedTextPanel?: OpenPastedTextPanel
}) {
  const findOpen = findRequest !== null
  const [focus, setFocus] = useState<number>()
  const git = useRemoteGit(workspace)
  const pendingMove = useRef<RemoteTerminalMove | undefined>(undefined)
  useLayoutEffect(() => {
    pendingMove.current = undefined
    if (!git || !git.current()) return
    const { identity, client, hostId, task, target } = git
    if (task.incognito || task.boss_managed || isPrivateRemoteDock(remoteDock(identity, task.id, target.cwd))) {
      forgetRemoteDock(identity, task.id)
      return
    }
    const transport = workspace.remotes.knownTerminalScope(hostId, identity)
    if (!transport) return
    pendingMove.current = remoteDockMoveOnVisit({
      identity, client, host: { hostId, transport }, task: task.id, cwd: target.cwd,
    }, workspace.remotes)
  }, [workspace, git?.identity, git?.client, git?.task.id, git?.task.incognito,
      git?.task.boss_managed, git?.target.cwd])
  useEffect(() => {
    const move = pendingMove.current
    pendingMove.current = undefined
    if (move && git?.current() && git.client === move.client) onTerminalMove(move)
  })
  useEffect(() => {
    focusComposer.current = () => setFocus((n) => (n ?? 0) + 1)
    return () => {
      focusComposer.current = null
    }
  }, [focusComposer])
  const [taskLinkError, setTaskLinkError] = useState<string | null>(null)
  const [annotationError, setAnnotationError] = useState<string | null>(null)
  const [forkRecoveryMessage, setForkRecoveryMessage] = useState<string | null>(null)
  const { selection, forks } = workspace.catalogs
  const forkState = useSnapshot(forks.state)
  const locale = useContext(DesktopLanguage)
  const { hostId, sessionId, draftProjectId, draftWorktree, draftIncognitoId, offline, connecting, landing } = useSnapshot(
    selection.state,
  )
  const client = hostId ? workspace.remotes.clientFor(hostId) : null
  // Keep the live view subscribed while the user reads an older match.
  const parked = useMemo(() => createTranscriptStore(), [hostId, sessionId, client, landing?.visit])
  useEffect(() => () => parked.clear(), [parked])
  const search = landing ? selection.landingTranscript : parked
  const result = useSnapshot(search)
  const visit = landing?.visit ?? 0
  const latestVisit = useRef(visit)
  latestVisit.current = visit
  const [rewindWarning, setRewindWarning] = useState<string | null>(null)
  useEffect(() => setRewindWarning(null), [search])
  const [outputFind, setOutputFind] = useState<OutputFind | null>(null)
  const [liveFindLanding, setLiveFindLanding] = useState<{
    taskId: string; key: string; rowKey: string; activityId?: string
  } | null>(null)
  useEffect(() => setLiveFindLanding(null), [hostId, sessionId, client])
  useEffect(() => {
    if (!findOpen) setLiveFindLanding(null)
  }, [findOpen])
  const searching = !!landing || !!result.targetMessage
  const store = searching ? search : selection.transcript
  const transcript = useSnapshot(store)
  const runtime = useSnapshot(selection.live)
  const activeLive = runtime.taskId === sessionId ? (runtime.live as LiveTranscript | null) : null
  const employeeRows = useEmployeePreviews(client, sessionId, activeLive?.session)
  const live = searching ? null : activeLive
  const paging = live ? selection.live : store
  const data: SavedTranscript | null = live
    ? { kind: 'window', window: live.window }
    : transcript.taskId === sessionId
      ? (transcript.data as SavedTranscript | null)
      : null
  const hosts = useSnapshot(workspace.remotes.state).hosts
  const identity = hostId && workspace.remotes.identityFor(hostId)
  useEffect(() => setTaskLinkError(null), [identity, sessionId])
  const [storedPositions, setStoredPositions] = useState<{
    identity: object
    scope: string | null
    positions: Map<string, TranscriptPosition>
  } | null>(null)
  useEffect(() => {
    if (!hostId || !identity) return
    let active = true
    void workspace.remotes.terminalScopeFor(hostId, identity).then((transportScope) => {
      if (!active) return
      const scope = transportScope && positionNamespace
        ? JSON.stringify([positionNamespace, transportScope])
        : null
      const positions = scope ? readTranscriptPositions(localStorage, scope) : new Map<string, TranscriptPosition>()
      setStoredPositions({ identity, scope, positions })
    }).catch(() => {
      if (active) setStoredPositions({ identity, scope: null, positions: new Map() })
    })
    return () => { active = false }
  }, [workspace, hostId, identity, positionNamespace])
  const positionStorage = storedPositions?.identity === identity ? storedPositions : null
  const positionsReady = !identity || positionStorage !== null
  function saveRemotePosition(host: string, hostIdentity: object, taskId: string, position: TranscriptPosition) {
    selection.savePosition(hostIdentity, taskId, position)
    if (!positionStorage?.scope || positionStorage.identity !== hostIdentity ||
        workspace.remotes.identityFor(host) !== hostIdentity) return
    const catalog = workspace.remotes.state.hosts[host]?.catalog
    if (!catalog || !('type' in catalog)) return
    const eligible = new Set(catalog.sessions.filter(desktopTaskCanRestore).map((task) => task.id))
    if (eligible.has(taskId)) rememberTranscriptPosition(positionStorage.positions, taskId, position)
    else positionStorage.positions.delete(taskId)
    try {
      writeTranscriptPositions(localStorage, positionStorage.scope, positionStorage.positions, (id) => eligible.has(id))
    } catch {}
  }
  const host = hostId ? hosts[hostId] : undefined
  const catalog = host?.catalog
  const task =
    catalog && 'type' in catalog ? catalog.sessions.find((item) => item.id === sessionId) : null
  const inspecting = task?.archived_at != null
  const checked = useRef<typeof search | null>(null)
  const parkedPosition = identity && sessionId
    ? selection.position(identity, sessionId) ?? positionStorage?.positions.get(sessionId)
    : undefined
  const resumeTail = !searching && checked.current !== search &&
    resumeAtLiveTail(parkedPosition, activeLive?.session.status ?? task?.status)
  const savedPosition = resumeTail ? { kind: 'tail' as const } : parkedPosition
  const missing =
    !searching && checked.current !== search && data?.kind === 'window'
      ? missingTranscriptEntry(savedPosition, data.window)
      : undefined
  useEffect(() => {
    if (!positionsReady || !client || !sessionId || offline || checked.current === search || (!data && !searching))
      return
    checked.current = search
    if (resumeTail && hostId && identity)
      saveRemotePosition(hostId, identity, sessionId, { kind: 'tail' })
    if (missing && hostId && identity && !search.targetMessage) {
      const current = selection.captureVisit(hostId, sessionId, client)
      void search.open(client, sessionId, missing, () => {
        if (current()) saveRemotePosition(hostId, identity, sessionId, { kind: 'tail' })
      })
    }
  }, [search, client, sessionId, offline, data, searching, missing, selection, hostId, identity, positionsReady, resumeTail])
  const drafts = identity ? remoteDraftStore(identity) : null
  useEffect(() => {
    if (!identity || !hostId || !drafts) return
    const host = hostId
    const hostIdentity = identity
    const draftStore = drafts
    let cancelled = false
    let timer: ReturnType<typeof setTimeout> | undefined
    async function loadRecoveryScope() {
      try {
        const scope = await workspace.remotes.terminalScopeFor(host, hostIdentity)
        if (cancelled || workspace.remotes.identityFor(host) !== hostIdentity) return
        if (scope) {
          remoteQueueJournal(hostIdentity).setScope(scope)
          draftStore.retryQueueRecovery()
          return
        }
      } catch {
        // Keep sends fenced until the host's recovery scope can be read.
      }
      if (!cancelled && workspace.remotes.identityFor(host) === hostIdentity)
        timer = setTimeout(() => void loadRecoveryScope(), 5000)
    }
    void loadRecoveryScope()
    return () => {
      cancelled = true
      if (timer !== undefined) clearTimeout(timer)
    }
  }, [workspace, hostId, identity, drafts])
  const [binding, setBinding] = useState<{ identity: object; queue: RemoteQueue } | null>(null)
  const [, changed] = useState(0)
  const queue = !inspecting && binding && binding.identity === identity ? binding.queue : null
  const checkpoints = !inspecting && hostId && identity ? workspace.catalogs.followUps.checkpointsFor(hostId, identity) : null
  const transcriptCheckpoint = useTranscriptCheckpoint(
    checkpoints, sessionId,
    sessionId ? queue?.queues[sessionId] as readonly QueuedMessage[] | undefined : undefined,
  )
  useEffect(() => {
    if (inspecting || !hostId || !identity || !sessionId) return
    const queue = workspace.catalogs.followUps.watch(hostId, identity, sessionId)
    if (!queue) return
    setBinding({ identity, queue })
    return subscribe(queue, () => changed((n) => n + 1))
  }, [workspace, hostId, identity, sessionId, inspecting])
  useEffect(() => {
    if (activeLive) queue?.observeLive(activeLive.session)
  }, [queue, activeLive])
  const forkScope = useRemoteTreeScope(workspace.remotes, hostId, identity || null)
  const landingCheckout = git ? JSON.stringify([git.target.daemon, git.target.cwd]) : null
  const gitOwner = useRemoteGitOwner(landingCheckout, forkScope)
  const forkRecovery = useForkRecovery(forkScope, inspecting ? null : task?.id ?? null, !!task?.incognito)
  useEffect(() => setForkRecoveryMessage(null), [identity, sessionId])
  const replies = identity ? workspace.catalogs.repliesFor(identity) : undefined
  const reading = !inspecting && !!data && !offline && !connecting && !searching
  useEffect(() => {
    if (!reading || !client || !hostId || !task || !replies) return
    return watchTaskRead(
      replies,
      task as AgentSession,
      readDelay,
      selection.captureVisit(hostId, task.id, client),
    )
  }, [reading, client, hostId, task?.id, task?.last_reply_at, replies, readDelay, selection])
  const projectId = draftProjectId ?? task?.project_id
  if (!hostId || !identity || !projectId || !drafts) return null
  const project = catalog?.projects.find((p) => p.id === projectId)
  const draftVisit = draftProjectId
    ? selection.captureDraft()
    : client && sessionId
      ? selection.captureVisit(hostId, sessionId, client)
      : null
  const directory: DraftDirectory = {
    name: projectName(projectId, hostId) ?? project?.name ?? 'No project',
    sessions: catalog && 'type' in catalog ? catalog.sessions : [],
    canStart: !!client && !!project,
    open: async (id) => {
      if (
        !draftVisit?.() ||
        workspace.remotes.identityFor(hostId) !== identity ||
        !catalog ||
        !('type' in catalog)
      )
        return false
      if (!id) return workspace.catalogs.startRemoteDraft(hostId, identity, projectId)
      const destination = catalog.sessions.find((item) => item.id === id)
      if (!destination || destination.project_id !== projectId) return false
      return selection.select(remoteTaskVisit(hostId, identity, destination))
    },
  }
  if (draftProjectId && project)
    return (
      <RemoteDraftComposer
        workspacePreferences={workspacePreferences}
        promptHandle={promptHandle}
        dictation={client?.connected && !offline && !connecting ? dictation : undefined}
        composerKeys={composerKeys}
        onSubmittedPrompt={onSubmittedPrompt}
        openPastedTextPanel={openPastedTextPanel}
        key={JSON.stringify([remoteFinderEditorOwner(identity), projectId, draftWorktree?.kind, draftWorktree?.path, draftIncognitoId])}
        workspace={workspace}
        hostId={hostId}
        identity={identity}
        projectId={projectId}
        path={project.path}
        projectless={isProjectlessPath(project.path, catalog?.projectlessRoot)}
        restoreFocus={() => focusComposer.current?.()}
        initialWorktree={draftWorktree ?? undefined}
        incognitoId={draftIncognitoId ?? undefined}
        directory={directory}
        client={client}
        focus={focus}
        onLand={onLand}
        onFinderDraft={onFinderDraft}
      />
    )
  if (!sessionId || !task) return null
  const currentVisit = client && selection.captureVisit(hostId, sessionId, client)
  const current = () =>
    !!currentVisit?.() &&
    workspace.remotes.identityFor(hostId) === identity &&
    workspace.remotes.clientFor(hostId) === client
  const actions = remoteComposerActions(
    client,
    current,
    async (session) => {
      if (client) await selection.live.open(client, session)
    },
    () => {
      if (client) void selection.transcript.retry(client)
      void workspace.remotes.connect(hostId).catch(() => {})
    },
    pickMacAttachments,
    queue,
    true,
    runtime.taskId === task.id && runtime.runtimeId ? runtime.work : null,
  )
  const TaskComposer = task.incognito ? Composer : RemoteSessionComposer
  const messages = (queue?.queues[sessionId] ?? []) as readonly QueuedMessage[]
  const steers = (queue?.previews[sessionId] ?? []) as readonly QueuedMessage[]
  const { previews, visibleIds } = transcriptQueue(data, steers, employeeRows, searching)
  const key = JSON.stringify([hostId, sessionId])
  const forkKey = forks.key(identity, sessionId)
  const attention =
    runtime.runtimeId && client && !offline
      ? selection.attention(hostId, sessionId, runtime.runtimeId)
      : null
  const input = runtime.userInput as PendingUserInput | null
  const permission = runtime.permission as PendingPermission | null
  const daemonRequest = runtime.daemonRequest as PendingPermission | null
  const { landingActivityId, landingRowKey } = transcriptLanding(
    data,
    result.targetMessage ?? undefined,
  )
  const dock = git && !task.boss_managed ? remoteDock(identity, task.id, git.target.cwd) : null
  const title = task.title.trim()
  const returnToLatest = () => {
    if (!current() || selection.state.landing?.visit !== landing?.visit) return
    saveRemotePosition(hostId, identity, sessionId, { kind: 'tail' })
    if (landing) selection.consumeLanding(landing.visit)
    else parked.clear()
  }
  return (
    <>
      <header className="task-header">
        {managedHeader || (
          <span className={home.taskTitle}>
            {title && title !== 'New task' ? title : task.auto_title?.trim() || 'New Task'}
          </span>
        )}
        {inspecting && <ArchivedEmployeeBadge task={task} bossProjectId={bossProjectId} />}
        {git && !task.boss_managed && (
          <TaskChangeButton client={git.client} task={git.task} cwd={git.target.cwd}
            onReview={request => { if (git.current()) onReview(request) }} />
        )}
        {pullControl}
        <TaskEnvironment key={JSON.stringify([hostId, task.id])} task={activeLive?.session ?? task as AgentSession}
          work={runtime.taskId === task.id ? runtime.work : null} onWork={onWork}
          git={git && !task.boss_managed ? {
            client: git.client, daemon: git.target.daemon, cwd: git.target.cwd, current: git.current,
          } : undefined}
          onReview={onReview} onCommit={onEnvironmentCommit} />
        {dock && <RemoteTerminalToggle dock={dock} command={terminal.terminalCommand} />}
        {panel !== 'git' && <FpsCounter />}
        {git && panel !== 'git' && <TaskPanelToggles panel={panel} toggle={togglePanel} />}
        {searching && (offline || !client || missing || !data) && (
          <button
            type="button"
            className="retry-button"
            onClick={returnToLatest}
          >
            Return to latest
          </button>
        )}
      </header>
      {git && dock && (
        <PersistedRemoteTerminalDock
          recoverSavedTerminals={recoverSavedTerminals}
          workspace={workspace}
          identity={identity}
          hostId={hostId}
          key={dock.key}
          dock={dock}
          git={git}
          {...terminal}
          stopTaskFromTerminal={() => {
            if (findOpen) return
            const composer = promptHandle?.current
            if (composer?.taskId === sessionId && composer.client === client) composer.stopFromTerminal()
          }}
          focusComposer={() => focusComposer.current?.()}
        />
      )}
      <div ref={body} className={styles.taskBody}>
        <TranscriptTop lifecycle={bossLifecycle}>
          {attention && daemonRequest && (
            <PermissionCard
              pinned
              key={runtime.daemonRequestRevision}
              permission={daemonRequest}
              onRespond={attention.respondPermission}
            />
          )}
        </TranscriptTop>
        {findOpen && client && !offline && (
          <TranscriptFind
            key={key + ':find:' + findRequest.revision}
            initialQuery={findRequest.initialQuery}
            client={client}
            taskId={sessionId}
            liveChange={activeLive}
            turnNavigation={turnNavigation}
            loadedWindow={data?.kind === 'window' ? data.window : null}
            inputRef={findInput}
            moveRef={moveMatch}
            onClose={closeFind}
            onOutputFind={setOutputFind}
            onFind={(match) => {
              if (!current()) return
              const liveMatch = match.live
              if (liveMatch) {
                if (activeLive?.session.id !== sessionId) return
                if (landing) selection.consumeLanding(landing.visit)
                else parked.clear()
                setLiveFindLanding({ taskId: sessionId, key: crypto.randomUUID(), ...liveMatch })
                return
              }
              setLiveFindLanding(null)
              selection.reveal(match, current)
            }}
          />
        )}
        {offline || !client ? (
          <button
            type="button"
            className="retry-button"
            onClick={() => void workspace.catalogs.reconnectHost(hostId).catch(() => {})}
          >
            {host?.needsAuth ? 'Password required' : 'Offline'}
          </button>
        ) : missing ? (
          <TaskLoadingMark key={key} started={transcript.taskId === sessionId ? transcript.loadingSince : null} />
        ) : data && (searching || (positionsReady && !missing)) ? (
          <RemoteRewindTranscript
            greeting={inspecting ? undefined : () => (
              <NewTaskGreeting
                saved
                client={client}
                task={task as AgentSession}
                store={drafts}
                label={directory.name}
                projectless={!!project && isProjectlessPath(project.path, catalog?.projectlessRoot)}
                blocked={!client.connected || connecting}
                current={current}
                restoreFocus={() => focusComposer.current?.()}
                onError={setTaskLinkError}
              />
            )}
            turnNavigation={turnNavigation}
            onTurnPage={messageId => {
              if (!current()) return
              setLiveFindLanding(null)
              selection.reveal(messageId, current)
            }}
            onTurnTail={searching ? returnToLatest : undefined}
            recovery={{ workspace, identity, hostId }}
            pendingCheckpointTurn={transcriptCheckpoint.pendingTurn}
            capturedCheckpoint={transcriptCheckpoint.captured}
            git={git}
            drafts={drafts}
            queue={queue}
            observe={async (session) => {
              await selection.live.open(client, session)
            }}
            onRewound={(warning) => {
              if (!current()) return
              setRewindWarning(warning)
              if (latestVisit.current === visit && search.targetMessage === result.targetMessage) {
                resetFind()
                if (searching) returnToLatest()
              }
              void selection.transcript.retry(client)
              void workspace.remotes.connect(hostId).catch(() => {})
            }}
            focusComposer={() => focusComposer.current?.()}
            key={searching ? key + ':match:' + visit : key}
            revealActivityId={landingActivityId}
            revealActivityRow={landingActivityId ? landingRowKey : undefined}
            revealMessageRow={searching && !landingActivityId ? landingRowKey : undefined}
            landingPath={git?.target.cwd ?? null}
            referencePath={git?.target.cwd ?? null}
            backgroundWork={runtime.taskId === task.id ? runtime.work : null}
            onWork={onWork}
            onReviewTurn={git ? (request) => {
              if (git.current()) onReview(request)
            } : undefined}
            landingDaemon={gitOwner.state === 'ready' ? git?.target.daemon : undefined}
            landingCheckout={landingCheckout ?? undefined}
            landingCurrent={() => {
              try {
                return !!git && !!landingCheckout && !!forkScope && git.current() &&
                  gitOwner.current() && remoteGitPushAllowed(localStorage, landingCheckout, forkScope)
              } catch { return false }
            }}
            client={client}
            task={task as AgentSession}
            onComposeMessage={inspecting ? undefined : (text) => {
              const catalog = workspace.remotes.state.hosts[hostId]?.catalog
              const latest = catalog && 'type' in catalog && catalog.sessions.find((row) => row.id === sessionId)
              if (!current() || !latest || !!latest.incognito !== !!task.incognito) return
              drafts.edit(latest, text)
              void drafts.save(latest).catch(() => {})
              setFocus((n) => (n ?? 0) + 1)
            }}
            onRunCodeBlock={dock && git ? (command) => {
              if (current() && git.current() && git.client.connected) dock.runCommand(command)
            } : undefined}
            counsel={counselCards}
            bossNotices={bossNotices}
            reportTasks={catalog?.sessions}
            onSentPaste={openPastedTextPanel && client
              ? paste => openPastedTextPanel(client, paste, current, () => focusComposer.current?.())
              : undefined}
            onLinkPress={(target, resolvedReference) => {
              if (!current()) return
              const link = transcriptTaskLink(target)
              if (!link) {
                const file = transcriptFileLink(git?.target.cwd, target, false, resolvedReference)
                if (file.kind === 'file' && git?.current()) {
                  setTaskLinkError(null)
                  onWorkspaceFileLink(file)
                } else if (file.kind !== 'external') {
                  setTaskLinkError('This file is on the remote host outside the task workspace.')
                } else {
                  void One.Linking.open(target).catch(console.error)
                }
                return
              }
              const linked = workspace.remotes.state.hosts[hostId]?.catalog?.sessions.find(
                (session) => session.id === link.taskId,
              )
              if (!linked) {
                setTaskLinkError(desktopText(locale, 'errors.task_link_unknown'))
                return
              }
              setTaskLinkError(null)
              void openRemoteTask(remoteTaskVisit(hostId, identity, linked), link.messageId)
            }}
            data={data}
            live={live ?? undefined}
            outputFind={outputFind}
            liveFindLanding={liveFindLanding?.taskId === sessionId ? liveFindLanding : null}
            forking={!!forkState.pending[forkKey] || !forkRecovery.ready || !!forkRecovery.pending}
            forkNotice={[forkRecoveryMessage ?? forkState.notices[forkKey], rewindWarning]
              .filter(Boolean).join(' ') || undefined}
            forkRecoveryPending={!!forkRecovery.pending}
            forkRecoveryError={forkRecovery.error}
            forkRecoveryBusy={!!forkState.pending[forkKey]}
            forkRecoveryChecking={!!forkState.checking[forkKey]}
            onCheckForkRecovery={client?.responseForkReceiptsAvailable && forkRecovery.pending
              ? () => {
                  setForkRecoveryMessage(null)
                  void forks.check(hostId, identity, sessionId, forkRecovery.pending!, forkRecovery)
                }
              : undefined}
            onClearForkRecovery={() => {
              try {
                if (forkRecovery.pending) forkRecovery.clear(forkRecovery.pending)
                forks.clearNotice(identity, sessionId)
                setForkRecoveryMessage(null)
              } catch {
                setForkRecoveryMessage('Could not clear fork recovery. Check local storage and retry.')
              }
            }}
            onFork={inspecting ? undefined : (turnCount, turnId, historyGeneration) =>
              void forks.fork(
                hostId, identity, sessionId, { turnCount, turnId, historyGeneration }, forkRecovery,
              )
            }
            steerPreviews={previews}
            removablePreviews={new Set(messages.map((message) => message.id))}
            onRemovePreview={queue ? (id) => queue.remove(sessionId, id) : undefined}
            refreshing={transcript.loading}
            loadingEarlier={live ? runtime.loadingEarlier : transcript.loadingEarlier}
            loadingPayload={live ? runtime.loadingPayload : transcript.loadingPayload}
            error={searching ? transcript.error : (runtime.error ?? transcript.error)}
            onRetry={() =>
              !searching && runtime.error
                ? void selection.live.open(client, task as AgentSession)
                : void store.retry(client)
            }
            onEarlier={() => void paging.earlier(client)}
            onMoreMessage={(id) => void paging.moreMessage(client, id)}
            onMoreActivity={(id, field) => void paging.moreActivity(client, id, field)}
            initialPosition={
              landingRowKey && visit !== 0
                ? {
                    kind: 'row',
                    key: landingRowKey,
                    viewOffset: 0,
                    revision: data.kind === 'window' ? data.window.revision : undefined,
                  }
                : savedPosition?.kind === 'row' && transcriptPositionEntryId(savedPosition)
                  ? {
                      ...savedPosition,
                      key: transcriptLanding(data, transcriptPositionEntryId(savedPosition)).landingRowKey!,
                      revision: data.kind === 'window' ? data.window.revision : undefined,
                    }
                  : savedPosition
            }
            onSavePosition={(position) => {
              if (searching && (visit !== 0 || !search.targetMessage)) return
              saveRemotePosition(hostId, identity, sessionId, position)
            }}
          />
        ) : transcript.error ? (
          <button type="button" className="retry-button" onClick={() => void store.retry(client)}>
            Retry
          </button>
        ) : (
          <TaskLoadingMark key={key} started={transcript.taskId === sessionId ? transcript.loadingSince : null} />
        )}
        {attention &&
          (input ? (
            <UserInputCard
              key={runtime.userInputRevision}
              input={input}
              draftKey={JSON.stringify([
                hostId, sessionId, runtime.runtimeId, activeLive?.session.turns.at(-1)?.id, input,
              ])}
              drafts={attention.drafts}
              onSubmit={attention.respondUserInput}
              supportsActions={
                runtime.supportsUserInputActions || input.requestId.startsWith('agent-ask-')
              }
              onClarify={attention.clarifyUserInput}
              onDismiss={attention.dismissUserInput}
            />
          ) : (
            permission && (
              <PermissionCard
                key={runtime.permissionRevision}
                permission={permission}
                onRespond={attention.respondPermission}
              />
            )
          ))}
        {client && checkpoints && (
          <CheckpointAlert
            checkpoints={checkpoints}
            taskId={sessionId}
            queueError={queue?.errors[sessionId]}
          />
        )}
        {queue && client && (
          <TaskFollowUps
            key={key + ':queue'}
            client={client}
            task={task as AgentSession}
            queue={queue}
            drafts={drafts}
            live={activeLive?.session}
            saved={data}
            boss={!!clearChat && !counsel}
            employee={!!employeeRoute}
            transcriptMessageIds={visibleIds}
            canSteer={runtime.taskId === sessionId && runtime.supportsSteer}
            focus={() => { if (current()) setFocus(n => (n ?? 0) + 1) }}
          />
        )}
        {!inspecting && <TranscriptAnnotationOffer
          key={JSON.stringify([remoteFinderEditorOwner(identity), sessionId, !!task.incognito, 'annotation'])}
          owner={body}
          focus={() => setFocus((n) => (n ?? 0) + 1)}
          store={drafts}
          task={task as AgentSession}
          fail={setAnnotationError}
          current={() => {
            const catalog = workspace.remotes.state.hosts[hostId]?.catalog
            const latest = catalog && 'type' in catalog && catalog.sessions.find((row) => row.id === sessionId)
            return current() && !!latest && !!latest.incognito === !!task.incognito
          }}
        />}
        {taskLinkError && <div role="alert">{taskLinkError}</div>}
        {annotationError && <div role="alert">{annotationError}</div>}
        {!inspecting && <ModelOptions
            accessScope={forkScope}
            transcriptReady={!!data}
            key={key + ':options'}
            client={compact && compact.client === client && compact.task.id === sessionId ? client : null}
            task={compact?.task.id === sessionId && compact.client === client ? compact.task : task as AgentSession}
            target={compact}
            disabled={!!(findOpen || input || permission || daemonRequest)}
            liveStatus={activeLive?.session.status}
            terminalFocused={() => !!terminal.terminalFocused.current}
        >
        <TaskComposer
          enterSteers={enterSteers}
          steerOldest={queue && !(runtime.taskId === sessionId && runtime.runtimeId && !runtime.supportsSteer)
            ? turnId => queue.steerOldest(sessionId, visibleIds, turnId)
            : undefined}
          promptHandle={promptHandle}
          dictation={client?.connected && !offline && !connecting && !inspecting ? dictation : undefined}
          dictationRemote={{ identity, current }}
          composerKeys={composerKeys}
          onSubmittedPrompt={onSubmittedPrompt}
          pasteSubmitWords={pasteSubmitWords}
          capturePasteAdvance={capturePasteAdvance}
          openPastedText={client && openPastedTextPanel
            ? (attachment, restoreFocus) => openPastedTextPanel(client, attachment, current, restoreFocus)
            : undefined}
          current={current}
          path={project?.path ?? ''}
          draftOwner={remoteDraftOwner(identity)}
          draftDirectory={directory}
          workspaceTarget={workspaceTarget}
          usageLive={activeLive}
          savedTranscript={data}
          counsel={counsel}
          openCounsel={openCounsel}
          openSideChat={openSideChat}
          chatIntro={chatIntro}
          employeeRoute={employeeRoute && { ...employeeRoute, supportsSteer: runtime.taskId === sessionId && runtime.supportsSteer }}
          clearChat={clearChat}
          landCheckout={landingCheckout ?? undefined}
          landTurn={landCandidate(task as AgentSession, activeLive?.session, data)}
          goalState={composerGoal(
            task as AgentSession,
            queue?.goals[sessionId],
            activeLive?.session,
          )}
          compact={compact && { ...compact, goalChanged: queue?.observeGoal }}
          onLand={onLand}
          onRename={(title) =>
            workspace.catalogs.renameRemoteTask(
              { hostId, identity, projectId: task.project_id, sessionId },
              title,
            )
          }
          focusRequest={focus}
          onFocusHandled={() => setFocus(undefined)}
          key={key + ':composer'}
          escapeBlocked={!!(findOpen || input || permission || daemonRequest)}
          task={task as AgentSession}
          store={drafts}
          client={client}
          {...actions}
        />
        </ModelOptions>}
      </div>
    </>
  )
}

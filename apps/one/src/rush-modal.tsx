import { useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { One } from 'one'
import { transcriptFileLink } from './transcript-file-link'
import { transcriptTaskLink } from './transcript-task-link'
import { revealWorkspacePath } from './workspace-tree-actions.macos'
import { Dialog, Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useSnapshot } from 'onyxia/valtio'
import type { PendingPermission, PendingUserInput, QueuedMessage } from '@waku/client'
import { desktopText, DesktopLanguage } from './desktop-language'
import { type RushTarget } from './rush-attention'
import { createLiveRuntimeStore, bindAttention } from './live-runtime-store'
import { createTranscriptStore } from './transcript-store'
import { TranscriptAnnotationOffer } from './annotation-offer'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import { TranscriptFind } from './transcript-find'
import {
  annotationShortcutBlocked,
  selectedTranscriptQuery,
  type TranscriptSelection,
} from './transcript-annotation'
import { transcriptLanding } from './transcript-landing'
import type { OutputFind } from './transcript-output-find'
import type { TurnNavigation } from './transcript-turn-navigation'
import { useRushFork, type RushForkOwner } from './rush-fork'
import { rushDraftDirectory } from './rush-drafts'
import type { DraftDirectory } from './saved-drafts'
import {
  createRushSearch,
  rushOpeningPrompt,
  rushShortcuts,
  type RushLiveMatch,
} from './rush-search'
import { RemoteRewindTranscript, type RewindOwner } from './remote-rewind-transcript'
import { useRemoteTreeScope } from './workspace-tree-persistence'
import { remoteGitPushAllowed, useRemoteGitOwner } from './remote-git-owner'
import { composerGoal } from './goal-command'
import { useEmployeePreviews } from './employee-preview'
import { TaskFollowUps } from './task-follow-ups'
import { transcriptQueue } from './transcript-queue'
import { CheckpointAlert, useTranscriptCheckpoint } from './checkpoint-alert'
import type { RushTranscriptAction } from './rush-transcript-action'
import { rushLanding } from './rush-landing'
import { dispatchComposerLand } from './landing-submission'
import { landCandidate } from './land-suggestion'
import { GitSuggestionAction, LandingFollowUpAction } from './land-suggestion-chip'
import { CommitReminder } from './git-panel-toggle'
import type { AutomaticConflict } from './auto-resolve-sync'
import type { LandingFollowUp } from './landing-follow-up'
import type { PaletteGit } from './palette-git'
import type { rushCheckout } from './rush-checkout'
import type { SavedTranscript } from './transcript-data'
import type { LiveTranscript } from './live-transcript'
import { TaskLoadingMark } from './task-loading-mark'
import { PermissionCard, UserInputCard } from './attention-card'
import type { InputDraft } from './input-draft'
import { taskTitle } from './task-row'
import type { CompactTarget } from './compact-context'
import { ModelOptions } from './model-options'
import { saveModelSettings } from './model-settings'
import { Composer } from './composer'
import { RemoteSessionComposer } from './remote-submission-recovery'
import { remoteComposerActions, remoteDraftStore } from './remote-composer'
import type { RemoteQueue } from './remote-follow-ups'
import { pickMacAttachments } from './attachment-picker.macos'
import common from './composer-workspace.style'
import styles from './rush-modal.style'

const Toggle = createButton(() => styles.toggle)
const Dismiss = createButton(() => styles.dismiss)
const noop = () => {}

export function RushModal({
  target,
  covered,
  recovery,
  checkout,
  boss,
  employee,
  taskCurrent,
  forkOwner,
  transcriptAction,
  localFiles,
  visitLink,
  canRun,
  checkpoints,
  reviewLanding,
  resolveLanding,
  followUp,
  owner,
  draftOwner,
  remote,
  directory,
  visitDraft,
  path,
  width,
  queue,
  drafts,
  answers,
  answerScope,
  steers,
  current,
  refresh,
  rename,
  toggle,
  dismiss,
}: {
  recovery: RewindOwner
  checkout: ReturnType<typeof rushCheckout>
  boss: boolean
  employee: boolean
  taskCurrent: () => boolean
  forkOwner: RushForkOwner
  transcriptAction: (action: RushTranscriptAction) => void
  localFiles: boolean
  visitLink: (link: NonNullable<ReturnType<typeof transcriptTaskLink>>) => Promise<boolean>
  canRun: boolean
  checkpoints: Parameters<typeof useTranscriptCheckpoint>[0]
  reviewLanding: () => void
  resolveLanding?: (conflict: AutomaticConflict) => void
  followUp: (offer: LandingFollowUp, commands: () => PaletteGit | null | undefined) => void
  target: RushTarget
  covered: ReturnType<typeof createLiveRuntimeStore>
  owner: string
  draftOwner: string
  remote: boolean
  directory: Omit<DraftDirectory, 'open'>
  visitDraft: (id: string | null, signal: AbortSignal) => Promise<boolean>
  path: string
  width: number
  queue: RemoteQueue
  drafts: ReturnType<typeof remoteDraftStore>
  answers: Map<string, InputDraft>
  answerScope: string
  steers: boolean
  current: () => boolean
  refresh: () => void
  rename: (title: string) => Promise<void>
  toggle: () => void
  dismiss: () => void
}) {
  const { task, client, enabled } = target
  const locale = useContext(DesktopLanguage)
  const pendingDraft = useRef<AbortController | null>(null)
  const active = useRef(false)
  const valid = () => active.current && current() && client.connected
  const popup = useRef<HTMLDivElement | null>(null)
  const [annotationError, setAnnotationError] = useState<string | null>(null)
  const [focusRequest, setFocusRequest] = useState<number>()
  const [notice, setNotice] = useState('')
  const saved = useMemo(createTranscriptStore, [])
  const live = useMemo(
    () =>
      createLiveRuntimeStore(() => {
        if (valid()) {
          void saved.retry(client)
          refresh()
        }
      }),
    [],
  )
  const search = useMemo(() => createRushSearch(client, task.id), [client, task.id])
  const history = useSnapshot(search.history)
  const historical = !!history.targetMessage
  const tail = useSnapshot(saved)
  const transcript = historical ? history : tail
  const findInput = useRef<HTMLInputElement | null>(null)
  const moveMatch = useRef<((delta: 1 | -1) => void) | null>(null)
  const keys = useRef<ReturnType<typeof rushShortcuts> | null>(null)
  useEffect(() => {
    const shortcuts = rushShortcuts(desktopShortcutProfile())
    keys.current = shortcuts
    window.addEventListener('blur', shortcuts.reset)
    return () => {
      keys.current = null
      window.removeEventListener('blur', shortcuts.reset)
    }
  }, [target.key])
  const lastQuery = useRef('')
  const [find, setFind] = useState<{
    query: string
    previous: HTMLElement | null
    revision: number
  } | null>(null)
  const [outputFind, setOutputFind] = useState<OutputFind | null>(null)
  const [liveMatch, setLiveMatch] = useState<RushLiveMatch | null>(null)
  const turns = useMemo<TurnNavigation>(
    () => ({ owner: target.key, handle: { current: null } }),
    [target.key],
  )
  function openSearch(popup: Element) {
    const selection = (
      window as unknown as { getSelection?: () => TranscriptSelection | null }
    ).getSelection?.()
    const seed = selectedTranscriptQuery(
      selection ?? null,
      popup.querySelector('[data-annotation-transcript]'),
    )
    if (find && (!seed || seed === findInput.current?.value)) {
      findInput.current?.focus()
      findInput.current?.select()
      return
    }
    setFind({
      query: seed ?? lastQuery.current,
      previous: find ? find.previous : (document.activeElement as HTMLElement | null),
      revision: (find?.revision ?? 0) + 1,
    })
  }
  function closeSearch() {
    if (findInput.current) lastQuery.current = findInput.current.value
    setFind(null)
    find?.previous?.focus()
  }
  const runtime = useSnapshot(live)
  useLayoutEffect(() => {
    const restore = covered.park(client)
    active.current = true
    void saved.open(client, task.id)
    void live.open(client, task)
    return () => {
      active.current = false
      pendingDraft.current?.abort()
      live.clear()
      search.history.clear()
      saved.clear()
      restore()
    }
  }, [client, task.id, covered, search])
  const session = runtime.live as LiveTranscript | null
  const paging = historical ? search.history : session ? live : saved
  const data: SavedTranscript | null =
    !historical && session
      ? { kind: 'window', window: session.window }
      : (transcript.data as SavedTranscript | null)
  const { landingActivityId, landingRowKey } = transcriptLanding(
    data,
    history.targetMessage ?? undefined,
  )
  // Consume the opening destination once. Returning from search or jumping to
  // the bottom must follow the live tail, even after a new turn arrives.
  const [opening, setOpening] = useState(true)
  const prompt = opening && data && !historical && !liveMatch ? rushOpeningPrompt(data) : undefined
  const around = prompt?.around ? prompt.id : undefined
  useLayoutEffect(() => {
    if (!opening || (!data && !historical)) return
    setOpening(false)
    if (around && valid() && !search.history.targetMessage)
      void search.history.open(client, task.id, around, () => {
        // A rewind removed the prompt. The separate tail remains available.
      })
  }, [opening, data, historical, around, search, client, task.id])
  const initialKey = landingRowKey ?? (prompt && !around ? 'message-' + prompt.id : undefined)
  const retry = () => void (historical ? search.history : saved).retry(client)
  const attention = bindAttention(live, valid)
  const input = runtime.userInput as PendingUserInput | null
  const permission = (runtime.daemonRequest ?? runtime.permission) as PendingPermission | null
  const cwd = task.workspace?.kind === 'worktree' ? task.workspace.path : path
  const compact: CompactTarget | null = cwd
    ? {
        task,
        client,
        cwd,
        remote,
        draft: false,
        current: valid,
        observe: async (next) => {
          if (valid()) await live.open(client, next)
        },
        notify: (message) => {
          if (valid()) setNotice(message)
        },
        goalChanged: (next) => {
          if (!valid() || next.id !== task.id) return
          queue.observeGoal(next)
          refresh()
        },
        saveModelOptions: async (next) => {
          if (!valid()) throw new Error('The task changed.')
          await saveModelSettings(client, next, task)
          if (valid()) refresh()
        },
      }
    : null
  const followUps = useSnapshot(queue)
  const employeeRows = useEmployeePreviews(client, task.id, session?.session)
  const messages = (followUps.queues[task.id] ?? []) as readonly QueuedMessage[]
  const { previews, visibleIds } = transcriptQueue(
    data,
    (followUps.previews[task.id] ?? []) as readonly QueuedMessage[],
    employeeRows,
    historical,
  )
  useEffect(() => {
    if (!remote && valid()) void queue.refresh(task.id)
  }, [queue, client, task.id, remote])
  useEffect(() => {
    if (session?.session.id === task.id && valid()) queue.observeLive(session.session)
  }, [queue, task.id, session])
  const checkpoint = useTranscriptCheckpoint(checkpoints, task.id, messages)
  const host = 'workspace' in recovery ? recovery : null
  const scope = useRemoteTreeScope(
    host?.workspace.remotes ?? null,
    host?.hostId ?? null,
    host?.identity ?? null,
  )
  const key = checkout?.target.linked
    ? JSON.stringify([checkout.target.daemon, checkout.target.cwd])
    : null
  const currentTask = () => valid() && taskCurrent()
  async function openLink(url: string, resolved?: boolean) {
    if (!currentTask()) return
    setNotice('')
    const link = transcriptTaskLink(url)
    if (link) {
      try {
        if (await visitLink(link)) dismiss()
        else if (currentTask()) setNotice(desktopText(locale, 'errors.task_link_unknown'))
      } catch {
        if (currentTask()) setNotice('Could not open the linked task.')
      }
      return
    }
    const file = transcriptFileLink(checkout?.target.cwd, url, localFiles, resolved)
    if (file.kind === 'external') {
      void One.Linking.open(url).catch(() => {
        if (currentTask()) setNotice('Could not open the link.')
      })
    } else if (file.kind === 'reveal') revealWorkspacePath(file.path)
    else if (file.kind === 'file' && checkout?.current()) transcriptAction(file)
    else
      setNotice(
        remote
          ? 'This file is on the remote host outside the task workspace.'
          : 'This file is on the daemon host.',
      )
  }
  const fork = useRushFork(target, forkOwner, scope, currentTask, checkout, dismiss)
  const gitOwner = useRemoteGitOwner(key, scope)
  const reminder = useContext(CommitReminder)
  const landing = rushLanding(
    target,
    checkout,
    valid,
    remote
      ? {
          scope,
          ready: gitOwner.state === 'ready',
          current: gitOwner.current,
        }
      : null,
  )
  const commands = () =>
    landing?.commands(setNotice, refresh, reviewLanding, resolveLanding, reminder, locale)
  const TaskComposer = remote && !task.incognito ? RemoteSessionComposer : Composer
  const actions = remoteComposerActions(
    client,
    valid,
    (task) => live.open(client, task),
    () => {
      refresh()
      void saved.retry(client)
    },
    pickMacAttachments,
    queue,
    true,
    runtime.runtimeId ? runtime.work : null,
    remote ? undefined : drafts.recordDirectPrompt,
  )
  return (
    <Dialog.Root
      open
      onOpenChange={(open, details) => {
        if (open) return
        if (details.reason === 'escape-key' && find) {
          details.cancel()
          closeSearch()
        } else dismiss()
      }}
    >
      <Dialog.Viewport className={styles.viewport}>
        <Dialog.Backdrop className={styles.backdrop} />
        <Dialog.Popup
          ref={popup}
          className={styles.page}
          style={{ width: width || '100%' }}
          onKeyDown={(event) => {
            event.stopPropagation()
            const action = keys.current?.match(event.nativeEvent, !!find)
            if (!action) return
            if (annotationShortcutBlocked(popup.current, document)) {
              keys.current?.reset()
              return
            }
            event.preventDefault()
            if (action === 'find') openSearch(event.currentTarget)
            else if (action === 'close-search') closeSearch()
            else if (action === 'dismiss') dismiss()
            else if (action === 'find-next' || action === 'find-previous') {
              moveMatch.current?.(action === 'find-next' ? 1 : -1)
            } else if (action === 'previous-turn' || action === 'next-turn') {
              const binding = turns.handle.current
              if (binding?.owner === turns.owner) binding.move(action)
            }
          }}
        >
          <div className={styles.header}>
            <Dialog.Title className={styles.title}>
              {taskTitle(task.title, task.auto_title)}
            </Dialog.Title>
            <Tooltip.Root>
              <Tooltip.Trigger render={<Toggle aria-pressed={enabled} onClick={toggle} />}>
                <svg
                  className={enabled ? styles.pulse : styles.icon}
                  width="13"
                  height="13"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  aria-hidden="true"
                >
                  <path d="M4 14a1 1 0 0 1-.78-1.63l9-11A.5.5 0 0 1 13 1.7l-1 6.8a1 1 0 0 0 1 1.15h6a1 1 0 0 1 .78 1.63l-9 11A.5.5 0 0 1 10 22.3l1-6.8a1 1 0 0 0-1-1.15z" />
                </svg>
                {desktopText(locale, enabled ? 'rush.enabled' : 'rush.toggle')}
              </Tooltip.Trigger>
              <Tooltip.Popup className={common.tooltip}>
                {desktopText(locale, 'rush.tooltip')}
              </Tooltip.Popup>
            </Tooltip.Root>
            <Dismiss onClick={dismiss}>{desktopText(locale, 'rush.dismiss')}</Dismiss>
          </div>
          {find && (
            <TranscriptFind
              key={find.revision}
              taskId={task.id}
              client={client}
              initialQuery={find.query}
              inputRef={findInput}
              moveRef={moveMatch}
              turnNavigation={turns}
              loadedWindow={data?.kind === 'window' ? data.window : null}
              liveChange={session}
              onOutputFind={setOutputFind}
              onClose={closeSearch}
              onFind={(match) => search.reveal(match, live.live?.session.id, valid, setLiveMatch)}
            />
          )}
          {data ? (
            <RemoteRewindTranscript
              backgroundWork={runtime.taskId === task.id ? runtime.work : null}
              onWork={
                checkout
                  ? (runtimeId, item) => {
                      if (
                        currentTask() &&
                        live.work?.runtimeId === runtimeId &&
                        live.work.taskId === task.id
                      )
                        transcriptAction({ kind: 'work', runtimeId, item })
                    }
                  : undefined
              }
              steerPreviews={previews}
              removablePreviews={new Set(messages.map((message) => message.id))}
              onRemovePreview={(id) => queue.remove(task.id, id)}
              onLinkPress={openLink}
              reportTasks={directory.sessions}
              revealLocalAttachments={localFiles}
              referencePath={checkout?.target.cwd}
              pendingCheckpointTurn={checkpoint.pendingTurn}
              capturedCheckpoint={checkpoint.captured}
              onReviewTurn={
                checkout
                  ? (request) => {
                      if (valid()) transcriptAction({ kind: 'review', request })
                    }
                  : undefined
              }
              onRunCodeBlock={
                checkout && canRun
                  ? (command, code, message) => {
                      if (valid()) transcriptAction({ kind: 'run', command, code, message })
                    }
                  : undefined
              }
              landingDaemon={landing?.daemon}
              landingCheckout={landing?.key}
              landingPath={landing ? checkout?.target.cwd : undefined}
              landingCurrent={() =>
                !!landing?.current() &&
                (!remote || (!!scope && remoteGitPushAllowed(localStorage, landing.key, scope)))
              }
              recovery={recovery}
              git={
                checkout && {
                  target: checkout.target,
                  current: () => valid() && checkout.current(),
                }
              }
              drafts={drafts}
              queue={queue}
              observe={async (next) => {
                if (valid()) await live.open(client, next)
              }}
              focusComposer={() => setFocusRequest((value) => (value ?? 0) + 1)}
              onRewound={(warning) => {
                if (!valid()) return
                setNotice(warning ?? '')
                setFind(null)
                setOutputFind(null)
                setLiveMatch(null)
                search.history.clear()
                void saved.retry(client)
                refresh()
              }}
              client={client}
              task={task}
              data={data}
              key={history.targetMessage ?? 'latest'}
              initialPosition={
                initialKey
                  ? {
                      kind: 'row',
                      key: initialKey,
                      viewOffset: 0,
                      revision: data.kind === 'window' ? data.window.revision : undefined,
                    }
                  : undefined
              }
              live={historical ? undefined : (session ?? undefined)}
              outputFind={outputFind}
              liveFindLanding={liveMatch}
              turnNavigation={turns}
              onTurnPage={(entryId) => search.reveal({ entryId }, undefined, valid, setLiveMatch)}
              onTurnTail={historical ? () => search.history.clear() : undefined}
              revealActivityId={landingActivityId}
              revealActivityRow={landingActivityId ? landingRowKey : undefined}
              revealMessageRow={historical && !landingActivityId ? landingRowKey : undefined}
              loadingEarlier={
                !historical && session ? runtime.loadingEarlier : transcript.loadingEarlier
              }
              loadingPayload={
                !historical && session ? runtime.loadingPayload : transcript.loadingPayload
              }
              refreshing={transcript.loading}
              error={runtime.error ?? transcript.error}
              onEarlier={() => void paging.earlier(client)}
              onMoreMessage={(id) => void paging.moreMessage(client, id)}
              onMoreActivity={(id, field) => void paging.moreActivity(client, id, field)}
              onRetry={retry}
              onSavePosition={noop}
              {...fork}
              onComposeMessage={(text) => {
                if (!currentTask()) return
                drafts.edit(task, text)
                void drafts.save(task).catch(() => {})
                setFocusRequest((value) => (value ?? 0) + 1)
              }}
            />
          ) : transcript.error ? (
            <button type="button" className="retry-button" onClick={retry}>
              {transcript.error}
            </button>
          ) : (
            <TaskLoadingMark started={transcript.loadingSince} />
          )}
          <TranscriptAnnotationOffer
            key={JSON.stringify([task.id, !!task.incognito, task.history_generation ?? 0])}
            owner={popup}
            store={drafts}
            task={task}
            current={currentTask}
            focus={() => setFocusRequest((value) => (value ?? 0) + 1)}
            fail={setAnnotationError}
          />
          {annotationError && <div role="alert">{annotationError}</div>}
          {input ? (
            <UserInputCard
              key={runtime.userInputRevision}
              input={input}
              draftKey={JSON.stringify([
                answerScope,
                task.id,
                runtime.runtimeId,
                session?.session.turns.at(-1)?.id,
                input,
              ])}
              drafts={answers}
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
                key={permission.requestId}
                permission={permission}
                onRespond={attention.respondPermission}
              />
            )
          )}
          {checkpoints && (
            <CheckpointAlert
              checkpoints={checkpoints}
              taskId={task.id}
              queueError={followUps.errors[task.id]}
            />
          )}
          <TaskFollowUps
            task={task}
            client={client}
            queue={queue}
            drafts={drafts}
            live={session?.session}
            saved={tail.data as SavedTranscript | null}
            boss={boss}
            employee={employee}
            transcriptMessageIds={visibleIds}
            canSteer={runtime.taskId === task.id && runtime.supportsSteer}
            focus={() => {
              if (currentTask()) setFocusRequest((value) => (value ?? 0) + 1)
            }}
          />
          {notice && <div role="status">{notice}</div>}
          <ModelOptions
            task={task}
            client={client}
            accessScope={owner}
            disabled={!compact}
            target={compact}
            transcriptReady={!!data}
            liveStatus={session?.session.status}
            onChange={
              compact ? (patch) => compact.saveModelOptions!({ ...task, ...patch }) : undefined
            }
          >
            <GitSuggestionAction.Provider value={null}>
              <LandingFollowUpAction.Provider
                value={(source, offer) => {
                  if (
                    source !== client ||
                    !landing ||
                    landing.key !== JSON.stringify([offer.daemon, offer.cwd])
                  )
                    return
                  if (landing.current()) followUp(offer, commands)
                }}
              >
                <TaskComposer
                  {...actions}
                  openPastedText={
                    checkout
                      ? (attachment) => {
                          if (currentTask()) transcriptAction({ kind: 'paste', attachment })
                        }
                      : undefined
                  }
                  focusRequest={focusRequest}
                  current={valid}
                  task={task}
                  client={client}
                  path={path}
                  store={drafts}
                  draftOwner={draftOwner}
                  draftDirectory={rushDraftDirectory(
                    directory,
                    visitDraft,
                    valid,
                    dismiss,
                    pendingDraft,
                  )}
                  enterSteers={steers}
                  steerOldest={
                    runtime.runtimeId && !runtime.supportsSteer
                      ? undefined
                      : async (turnId) => {
                          if (currentTask()) await queue.steerOldest(task.id, visibleIds, turnId)
                        }
                  }
                  disableEscapeStop
                  escapeBlocked={!!(find || input || permission)}
                  compact={compact}
                  landCheckout={landing?.key}
                  landTurn={landCandidate(
                    task,
                    session?.session,
                    tail.data as SavedTranscript | null,
                  )}
                  onLand={(source, owner) =>
                    dispatchComposerLand(source, owner, commands()?.land ?? null, setNotice, locale)
                  }
                  onRename={rename}
                  usageLive={session}
                  savedTranscript={tail.data as SavedTranscript | null}
                  goalState={composerGoal(task, followUps.goals[task.id], session?.session)}
                />
              </LandingFollowUpAction.Provider>
            </GitSuggestionAction.Provider>
          </ModelOptions>
        </Dialog.Popup>
      </Dialog.Viewport>
    </Dialog.Root>
  )
}

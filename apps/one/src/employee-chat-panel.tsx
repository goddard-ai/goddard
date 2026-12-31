import { useContext, useEffect, useMemo, useRef, useState, type ComponentProps } from 'react'
import { subscribe, useSnapshot } from 'onyxia/valtio'
import type {
  AgentSession,
  WakuClient,
  QueuedMessage,
  PendingUserInput,
  PendingPermission,
} from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import { DesktopSidePanel } from './desktop-side-panel'
import { SurfaceStrip } from './surface-chooser'
import { createTranscriptStore } from './transcript-store'
import type { InputDraft } from './input-draft'
import { TaskLoadingMark } from './task-loading-mark'
import { PermissionCard, UserInputCard } from './attention-card'
import { TaskFollowUps } from './task-follow-ups'
import type { RemoteQueue } from './remote-follow-ups'
import { transcriptQueue } from './transcript-queue'
import { bindAttention, createLiveRuntimeStore } from './live-runtime-store'
import type { LiveTranscript } from './live-transcript'
import type { SavedTranscript } from './transcript-data'
import { TranscriptView } from './transcript-view'
import { transcriptLanding } from './transcript-landing'
import { TranscriptAnnotationOffer } from './annotation-offer'
import type { EmployeeCheckout } from './employee-workspace'
import { Composer } from './composer'
import type { EmployeeRoute } from './employee-route'
import { employeeLanding, saveEmployeePosition, type EmployeeTab } from './employee-panel'
import { useEmployeePreviews } from './employee-preview'
import { pickMacAttachments } from './attachment-picker.macos'
import { stopOwnedTask } from './stop-recovering-task'
import panel from './pasted-text-attachment.style'
import styles from './employee-chat-panel.style'

type Props = Pick<
  ComponentProps<typeof Composer>,
  | 'store'
  | 'draftOwner'
  | 'draftDirectory'
  | 'onRename'
  | 'onLand'
  | 'checkQueuedSave'
  | 'enterSteers'
> & {
  answers: Map<string, InputDraft>
  watchQueue(id: string): RemoteQueue | null
  referencePath?: string
  checkout: EmployeeCheckout
  tab: EmployeeTab
  client: WakuClient
  task?: AgentSession
  route?: EmployeeRoute
  current(): boolean
  onLinkPress(target: string, resolved?: boolean): void
}

export function EmployeeChatPanel({
  tab,
  checkout,
  referencePath,
  answers,
  watchQueue,
  client,
  task,
  route,
  current,
  onLinkPress,
  ...composer
}: Props) {
  const locale = useContext(DesktopLanguage)
  const [landing, setLanding] = useState(() => employeeLanding(tab, task?.status))
  const { match, position } = landing
  const [parked, setParked] = useState(false)
  const [restoring, setRestoring] = useState(position?.kind === 'row')
  const historical = !!match || parked
  function returnToTail() {
    saveEmployeePosition(tab, { kind: 'tail' })
    setParked(false)
    setLanding({ position: { kind: 'tail' } })
  }
  const latest = useRef(current)
  latest.current = current
  const archived = task?.archived_at != null
  const id = task?.id
  const saved = useMemo(() => createTranscriptStore(), [client, id])
  const readingHistory = useRef(historical)
  readingHistory.current = historical
  const runtime = useMemo(
    () =>
      createLiveRuntimeStore(() => {
        if (id && !readingHistory.current && latest.current()) void saved.open(client, id)
      }),
    [saved, client, id],
  )
  useEffect(() => {
    if (!id) return
    let disposed = false
    if (position?.kind === 'row') {
      setRestoring(true)
      void saved
        .openParked(
          client,
          id,
          position,
          () => setParked(true),
          () => setParked(false),
        )
        .finally(() => {
          if (!disposed) setRestoring(false)
        })
    } else {
      void saved.open(client, id, match, match ? returnToTail : undefined)
    }
    return () => {
      disposed = true
      saved.clear()
    }
  }, [saved, id, client, match, position])
  useEffect(() => {
    if (!task || archived) return
    void runtime.open(client, task)
    return () => runtime.clear()
  }, [runtime, id, client, archived])
  const transcript = useSnapshot(saved)
  const active = useSnapshot(runtime)
  const live =
    !historical && !archived && active.taskId === id ? (active.live as LiveTranscript | null) : null
  const data: SavedTranscript | null = restoring
    ? null
    : live
      ? { kind: 'window', window: live.window }
      : transcript.taskId === id
        ? (transcript.data as SavedTranscript | null)
        : null
  const employeeRows = useEmployeePreviews(client, id, live?.session)
  const body = useRef<HTMLDivElement>(null)
  const [annotationError, setAnnotationError] = useState<string | null>(null)
  const [focus, setFocus] = useState(1)
  const [queue, setQueue] = useState<RemoteQueue | null>(null)
  const [, changed] = useState(0)
  const watch = useRef(watchQueue)
  watch.current = watchQueue
  useEffect(() => {
    const store = id && !archived ? watch.current(id) : null
    setQueue(store)
    if (store) return subscribe(store, () => changed((n) => n + 1))
  }, [client, id, archived])
  useEffect(() => {
    if (live) queue?.observeLive(live.session)
  }, [queue, live])
  const steers = (id && !archived ? (queue?.previews[id] ?? []) : []) as readonly QueuedMessage[]
  const { previews, visibleIds } = transcriptQueue(data, steers, employeeRows, historical)
  const attention =
    !archived && active.runtimeId && active.taskId === id ? bindAttention(runtime, current) : null
  const input = active.userInput as PendingUserInput | null
  const permission = active.permission as PendingPermission | null
  const request = active.daemonRequest as PendingPermission | null
  const paging = live ? runtime : saved
  const { landingActivityId, landingRowKey } = transcriptLanding(data, match)
  const retry = () =>
    active.error && task && !archived && !historical
      ? void runtime.open(client, task)
      : void saved.retry(client)
  return (
    <DesktopSidePanel
      data-employee-chat-panel=""
      surface="employee"
      aria-label={tab.label}
      className={panel.panel}
    >
      <SurfaceStrip />
      {!task ? (
        <div role="status">{desktopText(locale, 'right_panel.side_chat_unavailable')}</div>
      ) : (
        <div ref={body} className={styles.body}>
          {archived && (
            <div className={styles.notice}>{desktopText(locale, 'session.archived_chip')}</div>
          )}
          {attention && request && (
            <PermissionCard
              pinned
              key={active.daemonRequestRevision}
              permission={request}
              onRespond={attention.respondPermission}
            />
          )}
          {data ? (
            <TranscriptView
              key={historical ? 'history' : 'latest'}
              client={client}
              task={task}
              data={data}
              live={live ?? undefined}
              steerPreviews={historical ? undefined : previews}
              removablePreviews={new Set(queue?.queues[task.id]?.map((message) => message.id))}
              onRemovePreview={queue ? (id) => queue.remove(task.id, id) : undefined}
              onComposeMessage={
                route && !archived
                  ? (text) => {
                      if (!route.current()) return
                      composer.store.edit(task, text)
                      void composer.store.save(task).catch(() => {})
                      setFocus((n) => n + 1)
                    }
                  : undefined
              }
              refreshing={transcript.loading}
              loadingEarlier={live ? active.loadingEarlier : transcript.loadingEarlier}
              loadingPayload={live ? active.loadingPayload : transcript.loadingPayload}
              error={historical ? transcript.error : (active.error ?? transcript.error)}
              onRetry={retry}
              onEarlier={() => void paging.earlier(client)}
              onMoreMessage={(message) => void paging.moreMessage(client, message)}
              onMoreActivity={(activity, field) =>
                void paging.moreActivity(client, activity, field)
              }
              referencePath={referencePath}
              onLinkPress={onLinkPress}
              revealActivityId={landingActivityId}
              revealActivityRow={landingActivityId ? landingRowKey : undefined}
              revealMessageRow={match && !landingActivityId ? landingRowKey : undefined}
              initialPosition={
                landingRowKey
                  ? {
                      kind: 'row',
                      key: landingRowKey,
                      viewOffset: 0,
                      revision: data.kind === 'window' ? data.window.revision : undefined,
                    }
                  : position
              }
              onTurnTail={historical ? returnToTail : undefined}
              onSavePosition={(next) => saveEmployeePosition(tab, next)}
              forking={false}
              rewindReplacementRecorded={false}
              onBeginRewind={() => {}}
              onChangeRewind={() => {}}
              onCancelRewind={() => {}}
              onSubmitRewind={() => {}}
              onClearRewind={() => {}}
              onRestoreRewind={() => {}}
            />
          ) : transcript.error ? (
            <button className="retry-button" onClick={retry}>
              {transcript.error}
            </button>
          ) : (
            <TaskLoadingMark started={transcript.loadingSince} />
          )}
          {attention &&
            (input ? (
              <UserInputCard
                key={active.userInputRevision}
                input={input}
                draftKey={JSON.stringify([
                  task.id,
                  active.runtimeId,
                  live?.session.turns.at(-1)?.id,
                  input,
                ])}
                drafts={answers}
                onSubmit={attention.respondUserInput}
                supportsActions={
                  active.supportsUserInputActions || input.requestId.startsWith('agent-ask-')
                }
                onClarify={attention.clarifyUserInput}
                onDismiss={attention.dismissUserInput}
              />
            ) : (
              permission && (
                <PermissionCard
                  key={active.permissionRevision}
                  permission={permission}
                  onRespond={attention.respondPermission}
                />
              )
            ))}
          {queue && !archived && !historical && (
            <TaskFollowUps
              client={client}
              task={task}
              queue={queue}
              drafts={composer.store}
              boss={false}
              employee
              live={live?.session}
              saved={data}
              transcriptMessageIds={visibleIds}
              canSteer={active.supportsSteer}
              focus={() => {
                if (current()) setFocus((n) => n + 1)
              }}
            />
          )}
          {route && (
            <TranscriptAnnotationOffer
              owner={body}
              store={composer.store}
              task={task}
              current={current}
              focus={() => setFocus((n) => n + 1)}
              fail={setAnnotationError}
            />
          )}
          {annotationError && <div role="alert">{annotationError}</div>}
          {route && (
            <Composer
              {...composer}
              client={client}
              task={task}
              compact={null}
              employeeRoute={{ ...route, supportsSteer: active.supportsSteer }}
              usageLive={live}
              savedTranscript={data}
              employeePanel={checkout}
              focusRequest={focus}
              escapeBlocked={!!(input || permission || request)}
              pick={(valid) => pickMacAttachments(client, () => current() && valid())}
              stop={async () => {
                await stopOwnedTask(
                  client,
                  task.id,
                  current,
                  runtime.runtimeId ? runtime.work : null,
                )
                if (current()) route.refresh()
              }}
              send={async () => {
                throw new Error('The employee conversation changed.')
              }}
            />
          )}
        </div>
      )}
    </DesktopSidePanel>
  )
}

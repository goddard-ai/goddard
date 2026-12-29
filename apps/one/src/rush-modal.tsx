import { useContext, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { Dialog, Tooltip } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useSnapshot } from 'onyxia/valtio'
import type { PendingPermission, PendingUserInput } from '@waku/client'
import { desktopText, DesktopLanguage } from './desktop-language'
import { type RushTarget } from './rush-attention'
import { createLiveRuntimeStore, bindAttention } from './live-runtime-store'
import { createTranscriptStore } from './transcript-store'
import { TranscriptView } from './transcript-view'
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
  owner,
  remote,
  project,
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
  target: RushTarget
  covered: ReturnType<typeof createLiveRuntimeStore>
  owner: string
  remote: boolean
  project: string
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
  const active = useRef(false)
  const valid = () => active.current && current() && client.connected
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
  const transcript = useSnapshot(saved)
  const runtime = useSnapshot(live)
  useLayoutEffect(() => {
    const restore = covered.park(client)
    active.current = true
    void saved.open(client, task.id)
    void live.open(client, task)
    return () => {
      active.current = false
      live.clear()
      saved.clear()
      restore()
    }
  }, [client, task.id, covered])
  const session = runtime.live as LiveTranscript | null
  const paging = session ? live : saved
  const data: SavedTranscript | null = session
    ? { kind: 'window', window: session.window }
    : (transcript.data as SavedTranscript | null)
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
        goalChanged: refresh,
        saveModelOptions: async (next) => {
          if (!valid()) throw new Error('The task changed.')
          await saveModelSettings(client, next, task)
          if (valid()) refresh()
        },
      }
    : null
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
      onOpenChange={(open) => {
        if (!open) dismiss()
      }}
    >
      <Dialog.Viewport className={styles.viewport}>
        <Dialog.Backdrop className={styles.backdrop} />
        <Dialog.Popup
          className={styles.page}
          style={{ width: width || '100%' }}
          onKeyDown={(event) => {
            if (event.key === 'Escape' && !event.defaultPrevented && !event.isComposing) {
              event.preventDefault()
              dismiss()
            }
            event.stopPropagation()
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
          {data ? (
            <TranscriptView
              client={client}
              task={task}
              data={data}
              live={session ?? undefined}
              loadingEarlier={session ? runtime.loadingEarlier : transcript.loadingEarlier}
              loadingPayload={session ? runtime.loadingPayload : transcript.loadingPayload}
              refreshing={transcript.loading}
              error={runtime.error ?? transcript.error}
              onEarlier={() => void paging.earlier(client)}
              onMoreMessage={(id) => void paging.moreMessage(client, id)}
              onMoreActivity={(id, field) => void paging.moreActivity(client, id, field)}
              onRetry={() => void saved.retry(client)}
              onSavePosition={noop}
              forking={false}
              onBeginRewind={noop}
              onChangeRewind={noop}
              onCancelRewind={noop}
              onSubmitRewind={noop}
              rewindReplacementRecorded={false}
              onClearRewind={noop}
              onRestoreRewind={noop}
            />
          ) : transcript.error ? (
            <div role="alert">{transcript.error}</div>
          ) : (
            <TaskLoadingMark started={transcript.loadingSince} />
          )}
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
            <TaskComposer
              {...actions}
              current={valid}
              task={task}
              client={client}
              path={path}
              store={drafts}
              draftOwner={owner}
              draftDirectory={{
                name: project,
                sessions: [task],
                canStart: false,
                open: async () => false,
              }}
              enterSteers={steers}
              escapeBlocked
              compact={compact}
              onLand={() => setNotice('Open this task in the workspace to land its changes.')}
              onRename={rename}
              usageLive={session}
              savedTranscript={data}
              goalState={task.thread_goal}
            />
          </ModelOptions>
        </Dialog.Popup>
      </Dialog.Viewport>
    </Dialog.Root>
  )
}

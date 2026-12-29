import { DesktopLanguage } from './desktop-language'
import { useContext, useEffect, useState, type ComponentProps } from 'react'
import type { AgentSession, WakuClient } from '@waku/client'
import type { createComposerDraftStore } from './composer-draft-store'
import type { RemoteQueue } from './remote-follow-ups'
import type { RemoteWorkspace } from './remote-workspace-mount'
import type { useRemoteGit } from './remote-git-panel'
import { TranscriptView } from './transcript-view'
import { createRemoteRewind, createTaskRewind } from './remote-rewind'
import { inspectRewindReplacement, type PendingRewind } from './rewind-workflow'
import { restoreRewindDraft } from './restore-rewind-draft'
import type { RewindTarget } from './rewind-preflight'

type TranscriptProps = Omit<
  ComponentProps<typeof TranscriptView>,
  | 'rewindReplacementRecorded'
  | 'onBeginRewind'
  | 'onCancelRewind'
  | 'onChangeRewind'
  | 'onSubmitRewind'
  | 'onClearRewind'
  | 'onRestoreRewind'
>
export type RewindOwner =
  | { flow: Parameters<typeof createTaskRewind>[0] | null }
  | { workspace: RemoteWorkspace; identity: object; hostId: string }

type Edit = {
  target: RewindTarget
  text: string
  originalMessageVersion: string
  busy: boolean
  error: string | null
}

export function RemoteRewindTranscript({
  recovery,
  git,
  drafts,
  queue,
  observe,
  onRewound,
  focusComposer,
  ...props
}: TranscriptProps & {
  recovery: RewindOwner
  git: Pick<NonNullable<ReturnType<typeof useRemoteGit>>, 'target' | 'current'> | null
  drafts: ReturnType<typeof createComposerDraftStore>
  queue: RemoteQueue | null
  observe: (task: AgentSession) => Promise<void>
  onRewound: (warning: string | null) => void
  focusComposer: () => void
}) {
  const locale = useContext(DesktopLanguage)
  const [coordinator, setCoordinator] = useState<ReturnType<typeof createRemoteRewind> | null>(null)
  const [edit, setEdit] = useState<Edit>()
  const [pending, setPending] = useState<PendingRewind | null>(null)
  const [recorded, setRecorded] = useState(false)
  const [notice, setNotice] = useState('')
  const flow = 'flow' in recovery ? recovery.flow : undefined
  const remote = 'workspace' in recovery ? recovery : undefined
  const task = props.task
  const client = props.client as WakuClient
  useEffect(() => {
    let cancelled = false
    let retry: ReturnType<typeof setTimeout> | undefined
    setCoordinator(null)
    setPending(null)
    setRecorded(false)
    setNotice('')
    setEdit(undefined)
    if (!git || !queue || !client) return
    const current = () => !cancelled && git.current()
    const gitDaemon = git.target.daemon
    const activeQueue = queue
    const scheduleRetry = () => {
      if (cancelled || !current() || retry !== undefined) return
      retry = setTimeout(() => {
        retry = undefined
        void load()
      }, 5000)
    }
    async function load() {
      try {
        let next: ReturnType<typeof createTaskRewind>
        if (remote) {
          const transport = await remote.workspace.remotes.terminalScopeFor(
            remote.hostId,
            remote.identity,
          )
          if (!current()) return
          if (!transport) {
            scheduleRetry()
            return
          }
          next = createRemoteRewind(
            localStorage,
            JSON.stringify(['remote', transport]),
            client,
            current,
            drafts,
            activeQueue,
            observe,
            gitDaemon,
          )
        } else {
          if (!flow || !current()) return
          next = createTaskRewind(flow, client, current, drafts, activeQueue, observe, {
            daemon: gitDaemon,
          })
        }
        const saved = next.flow.pending(task.id)
        if (cancelled || !current()) return
        setCoordinator(next)
        setPending(saved)
        if (saved && !next.fence(task.id)) {
          setNotice('Wait for the current follow-up to finish before resolving recovery.')
          scheduleRetry()
          return
        }
        if (saved) {
          const found = await inspectRewindReplacement(client, saved)
          if (cancelled || !current()) return
          // A recovery action may have removed or replaced this record while
          // the daemon was checking the transcript.
          if (JSON.stringify(next.flow.pending(task.id)) !== JSON.stringify(saved)) return
          setRecorded(found === 'recorded')
        }
        setNotice('')
      } catch (error) {
        if (!cancelled && current()) {
          setNotice(error instanceof Error ? error.message : 'Could not read rewind recovery.')
          scheduleRetry()
        }
      }
    }
    void load()
    return () => {
      cancelled = true
      if (retry !== undefined) clearTimeout(retry)
    }
  }, [
    flow,
    remote?.workspace,
    remote?.identity,
    remote?.hostId,
    task.id,
    git?.target.cwd,
    git?.target.daemon,
    git?.target.projectPath,
    git?.target.base,
    git?.target.linked,
    task.incognito,
    queue,
    drafts,
    client,
  ])

  function report(error: unknown) {
    setNotice(error instanceof Error ? error.message : 'Could not rewind the task.')
  }
  return (
    <TranscriptView
      {...props}
      workspacePath={coordinator ? git?.target.cwd : null}
      forkNotice={[props.forkNotice, notice].filter(Boolean).join(' ') || undefined}
      rewindEdit={edit}
      rewindPending={pending}
      rewindReplacementRecorded={recorded}
      onBeginRewind={(target) => {
        if (!coordinator || edit || pending || props.forking) return
        void coordinator
          .prepare(target)
          .then((value) => setEdit({ ...value, busy: false, error: null }))
          .catch(report)
      }}
      onChangeRewind={(text) => setEdit((value) => (value ? { ...value, text } : value))}
      onCancelRewind={() => {
        setEdit(undefined)
        focusComposer()
      }}
      onSubmitRewind={() => {
        if (!coordinator || !edit || edit.busy || props.forking) return
        setEdit({ ...edit, busy: true, error: null })
        void coordinator
          .execute(edit, locale)
          .then((result) => {
            if (result.kind === 'complete') {
              setEdit(undefined)
              onRewound(result.warning)
            } else {
              setPending(coordinator.flow.pending(task.id))
              setEdit({
                ...edit,
                busy: false,
                error: result.message,
              })
            }
          })
          .catch((error) => {
            try {
              setPending(coordinator.flow.pending(task.id))
            } catch {}
            setEdit({
              ...edit,
              busy: false,
              error: error instanceof Error ? error.message : 'Could not rewind the task.',
            })
          })
      }}
      onRestoreRewind={() => {
        if (!coordinator || !pending || !git?.current()) return
        if (!coordinator.fence(task.id)) {
          setNotice('Wait for the current follow-up to finish before resolving recovery.')
          return
        }
        void coordinator.flow
          .restore(task.id, pending, (saved) => restoreRewindDraft(drafts, task, saved))
          .then(() => {
            if (!git.current()) return
            setNotice('The edited message and attachments were restored to the composer.')
            focusComposer()
          })
          .catch(report)
      }}
      onClearRewind={() => {
        if (!coordinator || !queue || !pending || !git?.current()) return
        try {
          if (!coordinator.fence(task.id))
            throw new Error('Wait for the current follow-up to finish before resolving recovery.')
          coordinator.flow.clearAfterInspection(task.id, pending)
          coordinator.unfence(task.id)
          setPending(null)
          setEdit(undefined)
          setRecorded(false)
          onRewound(null)
        } catch (error) {
          report(error)
        }
      }}
    />
  )
}

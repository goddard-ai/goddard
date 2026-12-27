import { remoteSubmission, type PendingSubmission } from './remote-submission'
import { useEffect, useState, type ComponentProps } from 'react'
import { useSnapshot } from 'onyxia/valtio'
import { Composer } from './composer'
import type { remoteComposerActions } from './remote-composer'

type Props = ComponentProps<typeof Composer>
export function useRemoteSubmission({
  store,
  owner,
  projectId,
  path,
  taskId,
  client,
  current,
  sessionId,
  privateTask = false,
  resolved,
}: {
  store: Props['store']
  owner: string
  projectId: string
  path: string
  taskId: string
  client: Props['client']
  current: () => boolean
  sessionId?: string
  privateTask?: boolean
  resolved?: (id: string | null) => Promise<void>
}) {
  const [notice, setNotice] = useState('')
  const [pending, setPending] = useState<PendingSubmission | null | undefined>(undefined)
  const [checking, setChecking] = useState(false)
  const state = useSnapshot(store)
  const [inFlight, setInFlight] = useState(false)
  const sending = !!state.sending[taskId] || inFlight
  const busy = sending || pending !== null || checking
  const journal = () =>
    remoteSubmission(
      localStorage,
      owner,
      projectId,
      path,
      store,
      sessionId,
      privateTask ? taskId : undefined,
    )
  function reload() {
    try {
      setInFlight(journal().sending())
      setPending(journal().read())
    } catch {
      setPending(undefined)
      setNotice('Could not read remote submission recovery.')
    }
  }
  useEffect(() => {
    reload()
    try {
      return journal().observe(reload)
    } catch {
      setNotice('Could not watch remote submission recovery.')
    }
  }, [store, owner, projectId, path, sessionId, privateTask, privateTask ? taskId : null])
  async function recover(park: boolean) {
    if (!pending || checking || sending || !client || !current()) return
    setChecking(true)
    try {
      const recovery = journal()
      if (!park) {
        const result = await recovery.checkDelivery(pending, client, current)
        if (result !== 'confirmed') {
          const location = {
            linked: 'The task uses this worktree.',
            unlinked: 'The task does not currently use this worktree.',
            unknown: 'Check the task before sending again.',
          }
          setNotice('Provider start is unconfirmed. ' + location[result])
          return
        }
      }
      if (!current()) return
      await recovery.finish(pending, park ? 'park' : 'confirmed')
      setNotice(
        park && pending.continuation
          ? 'Continue dismissed without resending.'
          : park
          ? privateTask
            ? 'Draft kept in memory.'
            : 'Draft saved.'
          : 'Message delivery confirmed.',
      )
      await resolved?.(park ? null : pending.taskId)
    } catch {
      setNotice('Could not finish recovery. Check the remote task and saved drafts.')
    } finally {
      reload()
      setChecking(false)
    }
  }

  const controls = (
    <>
      {notice && <div role="alert">{notice}</div>}
      {pending && !sending && (
        <div role="status">
          A message may have been sent before the connection closed.
          {pending.worktreePath && (
            <div>
              Remote worktree created at {pending.worktreePath}. Check the task location before
              retrying. Keeping the draft leaves the worktree in place.
            </div>
          )}
          <button
            type="button"
            className="retry-button"
            disabled={checking || !client}
            onClick={() => void recover(false)}
          >
            Check task
          </button>
          <button
            type="button"
            className="retry-button"
            disabled={checking || !client}
            onClick={() => void recover(true)}
          >
            {pending.continuation ? 'Dismiss' : 'Keep as draft'}
          </button>
        </div>
      )}
    </>
  )
  return { controls, busy, pending, setPending, journal, reload, setNotice }
}

export function RemoteSessionComposer({
  path,
  current,
  send,
  ...props
}: Omit<Props, 'send'> & {
  path: string
  current: () => boolean
  send: ReturnType<typeof remoteComposerActions>['send']
}) {
  const { task, store, client, draftOwner } = props
  const recovery = useRemoteSubmission({
    store,
    owner: draftOwner,
    projectId: task.project_id,
    path,
    taskId: task.id,
    sessionId: task.id,
    client,
    current,
  })
  return (
    <>
      {recovery.controls}
      <Composer
        {...props}
        sendBlocked={recovery.busy}
        send={async (selected, text, files, steer, annotations, source) => {
          const version = store.drafts[task.id]?.version ?? (source === 'continue' ? 0 : undefined)
          if (version === undefined || recovery.pending !== null)
            throw new Error('Check the remote draft before sending.')
          try {
            return await send(selected, text, files, steer, annotations, {
              source,
              journal: recovery.journal(),
              version,
            })
          } finally {
            recovery.reload()
          }
        }}
      />
    </>
  )
}

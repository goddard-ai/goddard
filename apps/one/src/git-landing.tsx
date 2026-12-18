import { landingStore, type WakuClient } from '@waku/client'
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react'

export function GitLanding({
  client,
  taskId,
  cwd,
  daemon,
  base,
  target,
  disabled,
  onChanged,
  onBusyChange,
  onResolveConflict,
}: {
  client: WakuClient
  taskId: string
  cwd: string
  daemon: string
  base: string | null
  target: string | null
  disabled: boolean
  onChanged: () => void
  onBusyChange: (busy: boolean) => void
  onResolveConflict: (prompt: string) => Promise<void>
}) {
  const store = landingStore(client)
  const subscribe = useCallback(
    (listener: () => void) => store.subscribe(taskId, cwd, listener),
    [store, taskId, cwd],
  )
  const getSnapshot = useCallback(() => store.get(taskId, cwd), [store, taskId, cwd])
  const view = useSyncExternalStore(subscribe, getSnapshot, getSnapshot)
  const [confirming, setConfirming] = useState(false)
  const [acknowledged, setAcknowledged] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const [aborting, setAborting] = useState(false)
  const abortInFlight = useRef(false)
  const jobId = view.job?.id ?? null
  const acknowledgementKey = jobId
    ? `goddard.one.landing-ack:${JSON.stringify([daemon, cwd, jobId])}`
    : null
  useEffect(() => {
    setAcknowledged(null)
    if (!acknowledgementKey || !jobId) return
    try {
      if (localStorage.getItem(acknowledgementKey) === 'resolved') setAcknowledged(jobId)
    } catch {
      // Keep the conflict visible when its acknowledgement cannot be read.
    }
  }, [acknowledgementKey, jobId])

  function acknowledgeConflict() {
    if (!acknowledgementKey || !jobId) return
    try {
      localStorage.setItem(acknowledgementKey, 'resolved')
      setAcknowledged(jobId)
      onChanged()
    } catch {
      setActionError('Could not save the landing resolution state.')
    }
  }
  const busy =
    view.phase === 'submitting' ||
    view.phase === 'canceling' ||
    view.job?.state === 'queued' ||
    view.job?.state === 'running'
  const outcome = view.job?.result?.type === 'land' ? view.job.result.outcome : null
  const conflict = !!outcome && 'conflict' in outcome && acknowledged !== view.job?.id
  useEffect(() => {
    onBusyChange(!!busy || aborting || view.phase === 'unavailable' || conflict)
    return () => onBusyChange(false)
  }, [busy, aborting, view.phase, conflict, onBusyChange])

  async function abortLanding() {
    if (abortInFlight.current || !conflict) return
    abortInFlight.current = true
    setAborting(true)
    setActionError(null)
    try {
      const response = await client.request(
        { type: 'workspace', operation: { type: 'abortSync', cwd } },
        taskId,
      )
      if (response.type !== 'workspace' || response.result.type !== 'ack')
        throw new Error('Could not confirm that the landing was aborted.')
      acknowledgeConflict()
    } catch (cause) {
      setActionError(
        `${cause instanceof Error ? cause.message : 'Could not abort the landing.'} Check the checkout before retrying.`,
      )
    } finally {
      abortInFlight.current = false
      setAborting(false)
    }
  }
  return (
    <section>
      {target && (
        <button
          type="button"
          disabled={
            disabled ||
            !!busy ||
            conflict ||
            view.phase === 'unavailable' ||
            !client.landingQueueAvailable
          }
          onClick={() => setConfirming(true)}
        >
          Land onto {target}
        </button>
      )}
      {confirming && (
        <div
          role="dialog"
          aria-label="Land changes"
          onKeyDown={(event) => {
            if (event.key === 'Escape') setConfirming(false)
          }}
        >
          <p>Land this worktree’s commits onto {target}?</p>
          <button
            type="button"
            disabled={disabled || !!busy}
            onClick={() => {
              setConfirming(false)
              void store
                .land(taskId, cwd, base)
                .then(onChanged)
                .catch(() => onChanged())
            }}
          >
            Land changes
          </button>
          <button type="button" onClick={() => setConfirming(false)}>
            Cancel
          </button>
        </div>
      )}
      {!client.landingQueueAvailable && target && <p>Landing is unavailable on this daemon.</p>}
      {view.phase === 'unavailable' && (
        <p role="alert">
          {view.error}{' '}
          <button type="button" onClick={() => store.retryStatus(taskId, cwd)}>
            Check status
          </button>
        </p>
      )}
      {view.phase === 'submitting' && <p role="status">Starting landing…</p>}
      {view.job?.state === 'queued' && (
        <p role="status">
          Queued for landing {view.job.position ? `(${view.job.position})` : ''}{' '}
          <button
            type="button"
            disabled={view.phase === 'canceling'}
            onClick={() => void store.cancel(taskId, cwd)}
          >
            Cancel landing
          </button>
        </p>
      )}
      {view.job?.state === 'running' && <p role="status">Landing changes…</p>}
      {view.job?.state === 'canceled' && <p role="status">Landing canceled.</p>}
      {view.job?.result?.type === 'failed' && <p role="alert">{view.job.result.message}</p>}
      {outcome && 'landed' in outcome && <p role="status">Landed onto {outcome.landed.base}.</p>}
      {outcome && 'alreadyLanded' in outcome && (
        <p role="status">Already landed onto {outcome.alreadyLanded.base}.</p>
      )}
      {conflict && outcome && 'conflict' in outcome && (
        <div role="alert">
          <p>
            Landing onto {outcome.conflict.base} stopped on conflicts. Resolve the{' '}
            {outcome.conflict.in_progress} before landing again. {outcome.conflict.files.join(', ')}
          </p>
          <button
            type="button"
            disabled={aborting}
            onClick={() => {
              const description = `Landing onto ${outcome.conflict.base} stopped on conflicts. Resolve the conflicts, complete the ${outcome.conflict.in_progress}, and finish landing the worktree onto ${outcome.conflict.base}.`
              void onResolveConflict(description).catch((cause) =>
                setActionError(
                  cause instanceof Error ? cause.message : 'Could not prepare resolution prompt.',
                ),
              )
            }}
          >
            Resolve in chat
          </button>
          <button type="button" disabled={aborting} onClick={() => void abortLanding()}>
            {aborting ? 'Aborting…' : 'Abort landing'}
          </button>
          <button type="button" disabled={aborting} onClick={acknowledgeConflict}>
            I resolved the landing
          </button>
        </div>
      )}
      {actionError && <p role="alert">{actionError}</p>}
    </section>
  )
}

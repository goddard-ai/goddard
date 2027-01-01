import { abortLabel, conflictSummary } from './git-conflict-text'
import { AlertDialog } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { GitActionIcon } from './git-action-icon'
import { DesktopLanguage, desktopText } from './desktop-language'
import { landingConfirmation, landingProgress } from './git-landing-labels'
import styles from './git-landing.style'
import panel from './git-panel.style'
import { offerLandedPush } from './landing-follow-up'
import { AutoResolveLanding, CommitReminder, LandingTasks } from './git-panel-toggle'
import { useGitModalKeys } from './use-git-shortcuts'
import { GitSyncConflict } from './git-sync-conflict'
import { refreshLandedBase, submitQueuedLanding } from './landing-command'
import { landingAcknowledgementKey, landingReceipts } from './landing-receipt'
import {
  checkLandingQueue,
  landingResolutionPrompt,
  legacyConflict,
  mergeLandingInstead,
  ownsLandingConflict,
  verifyLandingCheckout,
} from './git-landing-recovery'
import { landingStore, type LandTarget, type WakuClient } from '@waku/client'
import { useCallback, useContext, useEffect, useRef, useState, useSyncExternalStore } from 'react'

type Props = {
  client: WakuClient
  taskId: string
  historyGeneration: number
  incognito: boolean
  cwd: string
  daemon: string
  remoteScope?: string
  base: string | null
  target: (LandTarget & { head?: string | null }) | null
  current: () => boolean
  disabled: boolean
  onChanged: () => void
  onBusyChange: (busy: boolean) => void
  onResolveConflict: (prompt: string) => Promise<void>
  onDismiss?: () => void
  onWarning: (message: string) => void
  showDialog: boolean
}

export function GitLanding(props: Props) {
  const legacyKey = `goddard.one.legacy-landing:${JSON.stringify([props.daemon, props.cwd])}`
  const [legacyPending, setLegacyPending] = useState(() => {
    try {
      return localStorage.getItem(legacyKey) !== null
    } catch {
      return true
    }
  })
  if (!props.client.landingQueueAvailable || legacyPending)
    return (
      <LegacyLanding
        {...props}
        onChanged={() => {
          try {
            setLegacyPending(localStorage.getItem(legacyKey) !== null)
          } catch {
            setLegacyPending(true)
          }
          props.onChanged()
        }}
      />
    )
  return <QueuedLanding {...props} />
}

const LandButton = createButton(() => styles.land)

function LandingPrompt({
  target,
  disabled,
  onConfirm,
  progress,
}: {
  target: LandTarget
  progress: string | null
  disabled: boolean
  onConfirm: () => void
}) {
  const locale = useContext(DesktopLanguage)
  const { label, title, description } = landingConfirmation(locale, target)
  const [open, setOpen] = useState(false)
  const trigger = useRef<HTMLButtonElement>(null)
  const card = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (open) card.current?.focus()
  }, [open])
  function dismiss() {
    setOpen(false)
    trigger.current?.focus()
  }
  function confirm() {
    if (!open || disabled) return
    dismiss()
    onConfirm()
  }
  const keys = useGitModalKeys(open, dismiss, confirm)
  return (
    <>
      <LandButton
        ref={trigger}
        type="button"
        disabled={disabled}
        aria-busy={!!progress}
        aria-haspopup="dialog"
        onClick={() => setOpen(true)}
      >
        {progress ? (
          <GitActionIcon name="loading" size={12} />
        ) : (
          <img className={styles.merge} alt="" src="/git-merge.svg" />
        )}
        {progress ?? label}
      </LandButton>
      <AlertDialog.Root
        open={open}
        onOpenChange={(next) => {
          if (!next) dismiss()
        }}
      >
        <AlertDialog.Viewport>
          <AlertDialog.Backdrop />
          <AlertDialog.Popup ref={card} tabIndex={0} className={panel.confirmCard} {...keys}>
            <AlertDialog.Title className={panel.confirmTitle}>{title}</AlertDialog.Title>
            <AlertDialog.Description className={panel.confirmText}>
              {description}
            </AlertDialog.Description>
            <div className={panel.confirmActions}>
              <AlertDialog.Close className={panel.cancel}>
                {desktopText(locale, 'common.cancel')}
              </AlertDialog.Close>
              <button type="button" className={panel.confirm} disabled={disabled} onClick={confirm}>
                {label}
              </button>
            </div>
          </AlertDialog.Popup>
        </AlertDialog.Viewport>
      </AlertDialog.Root>
    </>
  )
}

function QueuedLanding({
  client,
  taskId,
  historyGeneration,
  incognito,
  cwd,
  daemon,
  remoteScope,
  base,
  target,
  disabled,
  current,
  onChanged,
  onBusyChange,
  onResolveConflict,
  onDismiss,
  onWarning,
  showDialog,
}: Props) {
  const landingTasks = useContext(LandingTasks)
  const automatic = useContext(AutoResolveLanding)
  const remind = useContext(CommitReminder)
  const locale = useContext(DesktopLanguage)
  const store = landingStore(client)
  const subscribe = useCallback(
    (listener: () => void) => store.subscribe(taskId, cwd, listener),
    [store, taskId, cwd],
  )
  const getSnapshot = useCallback(() => store.get(taskId, cwd), [store, taskId, cwd])
  const view = useSyncExternalStore(subscribe, getSnapshot, getSnapshot)
  const [acknowledged, setAcknowledged] = useState<string | null>(null)
  const [checked, setChecked] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const [action, setAction] = useState<'merge' | 'abort' | 'resolve' | null>(null)
  const recovering = action !== null
  const recoveryInFlight = useRef(false)
  const jobId = view.job?.id ?? null
  const acknowledgementKey = jobId
    ? landingAcknowledgementKey(daemon, cwd, jobId, remoteScope)
    : null
  useEffect(() => {
    setAcknowledged(null)
    if (!acknowledgementKey || !jobId) return
    try {
      if (localStorage.getItem(acknowledgementKey) === 'resolved') setAcknowledged(jobId)
    } catch {
      // Keep the conflict visible when its acknowledgement cannot be read.
    }
    setChecked(acknowledgementKey)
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
  const progress = landingProgress(locale, view)
  const outcome = view.job?.result?.type === 'land' ? view.job.result.outcome : null
  function receipts() {
    let storage: Storage | null = null
    try {
      storage = localStorage
    } catch {}
    return landingReceipts({ daemon, taskId, cwd, historyGeneration, incognito }, storage, locale)
  }
  useEffect(() => {
    if (incognito || view.phase !== 'known' || !client.landingReceiptsAvailable) return
    let active = true
    void receipts()
      .recover(client, () => active && current())
      .then((changed) => {
        if (active && changed) onChanged()
      })
      .catch(() => {
        if (active)
          setActionError('Could not recover the landing notice. Reopen Git to check again.')
      })
    return () => {
      active = false
    }
  }, [
    client,
    daemon,
    taskId,
    cwd,
    historyGeneration,
    incognito,
    view.phase,
    jobId,
    view.job?.state,
  ])
  function submitLanding(resolved: string | null, strategy: 'rebase' | 'merge') {
    let storage: Storage | null = null
    try {
      storage = localStorage
    } catch {}
    let submitted: string | undefined
    return submitQueuedLanding(
      client,
      { daemon, taskId, cwd, historyGeneration, incognito },
      resolved,
      strategy,
      storage,
      onChanged,
      setActionError,
      (id) => { submitted = id },
      landingTasks(client),
      locale,
    ).then(async (result) => {
      const job = store.get(taskId, cwd).job
      if ('landed' in result && submitted && job?.id === submitted && job.taskId === taskId &&
          job.kind === 'land' && await verifyLandingCheckout(client, cwd, job).catch(() => false)) {
        offerLandedPush(client, { daemon, taskId, cwd, historyGeneration, incognito }, result.landed.base)
      }
      if (remind && submitted && job?.id === submitted && job.taskId === taskId &&
          'alreadyLanded' in result && current() && await verifyLandingCheckout(client, cwd, job) && current()) {
        remind({ scope: { client, daemon, cwd, current, remoteOwner: remoteScope },
          landingTaskId: taskId, historyGeneration, incognito })
      }
      if (automatic && submitted && job?.id === submitted && 'conflict' in result && current() &&
          await verifyLandingCheckout(client, cwd, job) && ownsLandingConflict(job, taskId, cwd, client) &&
          // Merge Instead already holds the recovery guard for this submission.
          (strategy === 'merge' || !recoveryInFlight.current) && current()) {
        recoveryInFlight.current = true
        setAction('resolve')
        try {
          await automatic({
            scope: { client, daemon, cwd, current, remoteOwner: remoteScope },
            target: { cwd }, landingTaskId: taskId, historyGeneration, incognito,
            panelBase: result.conflict.base,
            attempt: { jobId: submitted },
          })
          if (localStorage.getItem(landingAcknowledgementKey(daemon, cwd, submitted, remoteScope)) === 'resolved')
            setAcknowledged(submitted)
        } finally {
          if (strategy !== 'merge') {
            recoveryInFlight.current = false
            setAction(null)
          }
        }
      }
      return result
    })
  }
  const conflict = !!outcome && 'conflict' in outcome && acknowledged !== view.job?.id
  useEffect(() => {
    onBusyChange(!!busy || recovering || view.phase === 'unavailable' || conflict)
    return () => onBusyChange(false)
  }, [busy, recovering, view.phase, conflict, onBusyChange])

  const [verifiedJob, setVerifiedJob] = useState<string | null>(null)
  const job = view.job
  const verifying = conflict && job?.taskId === taskId && job.cwd !== cwd && verifiedJob !== job.id
  useEffect(() => {
    if (!verifying || !job) return
    let active = true
    void verifyLandingCheckout(client, cwd, job).then(
      () => { if (active) setVerifiedJob(job.id) },
      () => { if (active) setActionError('Could not verify the landing checkout.') },
    )
    return () => { active = false }
  }, [verifying, client, cwd, job])
  const owned = !verifying && view.phase === 'known' && ownsLandingConflict(job, taskId, cwd, client)
  async function recover(kind: 'merge' | 'abort' | 'resolve') {
    if (
      recoveryInFlight.current ||
      (kind === 'merge' && disabled) ||
      !conflict ||
      !owned ||
      !current() ||
      !outcome ||
      !('conflict' in outcome)
    )
      return
    const stillCurrent = () => {
      const latest = store.get(taskId, cwd)
      return (
        current() &&
        latest.phase === 'known' &&
        latest.job?.id === jobId &&
        ownsLandingConflict(latest.job, taskId, cwd, client)
      )
    }
    if (!view.job || !stillCurrent()) return
    recoveryInFlight.current = true
    setAction(kind)
    setActionError(null)
    try {
      await checkLandingQueue(client, view.job, cwd)
      if (!stillCurrent()) throw new Error('The selected landing changed.')
      if (kind === 'resolve') {
        await onResolveConflict(landingResolutionPrompt(outcome.conflict, locale))
        if (current()) onDismiss?.()
        return
      }
      if (kind === 'merge') {
        await mergeLandingInstead(
          client,
          taskId,
          cwd,
          outcome.conflict,
          stillCurrent,
          acknowledgeConflict,
          (resolved) => submitLanding(resolved, 'merge'),
        )
        return
      }
      const response = await client.request(
        { type: 'workspace', operation: { type: 'abortSync', cwd } },
        taskId,
      )
      if (response.type !== 'workspace' || response.result.type !== 'ack')
        throw new Error('Could not confirm that the landing was aborted.')
      acknowledgeConflict()
    } catch (cause) {
      setActionError(
        `${cause instanceof Error ? cause.message : 'Could not recover the landing.'} Check the checkout before retrying.`,
      )
    } finally {
      recoveryInFlight.current = false
      setAction(null)
      if (kind !== 'resolve') onChanged()
    }
  }
  useEffect(() => {
    if (!onDismiss || busy || recovering || (verifying && !actionError)) return
    if (actionError) onWarning(actionError)
    if (actionError || !owned || !conflict) onDismiss()
  }, [onDismiss, onWarning, busy, recovering, verifying, actionError, owned, conflict])
  const dialog = showDialog && owned && conflict && checked === acknowledgementKey &&
    outcome && 'conflict' in outcome ? (
      <GitSyncConflict
        key={jobId}
        conflict={outcome.conflict}
        landing={outcome.conflict.base}
        canMerge={!disabled && outcome.conflict.in_progress === 'rebase'}
        disabled={recovering}
        checkout={{
          client, cwd, local: daemon === 'local',
          current: () => current() && store.get(taskId, cwd).job?.id === jobId,
        }}
        onDismiss={onDismiss}
        onAction={(kind) => void recover(kind)}
      />
    ) : null
  if (onDismiss) return dialog
  return (
    <section className={styles.section}>
      {dialog}
      {target && showDialog && !conflict && (
        <LandingPrompt
          key={JSON.stringify([daemon, taskId, cwd, base, target.branch, target.ahead, target.head, historyGeneration, incognito])}
          target={target}
          progress={progress}
          disabled={disabled || !!busy || recovering || conflict ||
            view.phase === 'unavailable' || !client.landingQueueAvailable}
          onConfirm={() => {
            if (!current()) return
            void submitLanding(base, 'rebase')
              .catch((cause) =>
                setActionError(
                  cause instanceof Error ? cause.message : 'Could not save landing notice.',
                ),
              )
              .finally(onChanged)
          }}
        />
      )}
      {view.phase === 'unavailable' && (
        <p role="alert">
          {view.error}{' '}
          <button type="button" onClick={() => {
            if (!current()) return
            void store.retryStatus(taskId, cwd, { inspectCheckout: true }).then(() => {
              if (current() && store.get(taskId, cwd).phase === 'known') onChanged()
            })
          }}>
            {desktopText(locale, 'git_panel.land_refresh_status')}
          </button>
        </p>
      )}
      {view.expired && <p role="alert">{desktopText(locale, 'git_panel.land_result_unknown')}</p>}
      {(!target || !showDialog || conflict) && progress && <p role="status">{progress}</p>}
      {view.job?.state === 'canceled' && <p role="status">{desktopText(locale, 'git_panel.land_canceled')}</p>}
      {view.job?.result?.type === 'failed' && <p role="alert">{view.job.result.message}</p>}
      {outcome && 'landed' in outcome && <p role="status">{desktopText(locale, 'git_panel.landed', {base: outcome.landed.base})}</p>}
      {outcome && 'alreadyLanded' in outcome && (
        <p role="status">{desktopText(locale, 'git_panel.already_landed', {base: outcome.alreadyLanded.base})}</p>
      )}
      {conflict && outcome && 'conflict' in outcome && (
        <div role="alert">
          <p>
            {desktopText(locale, 'git_panel.land_conflict_description', { base: outcome.conflict.base })}{' '}
            {conflictSummary(locale, outcome.conflict)}
          </p>
          <button
            type="button"
            disabled={recovering || !owned}
            onClick={() => void recover('resolve')}
          >
            {desktopText(locale, 'git_panel.resolve_in_chat')}
          </button>
          {owned && outcome.conflict.in_progress === 'rebase' && (
            <button
              type="button"
              disabled={recovering || disabled}
              onClick={() => void recover('merge')}
            >
              {desktopText(locale, 'git_panel.merge_instead')}
            </button>
          )}
          <button type="button" disabled={recovering || !owned} onClick={() => void recover('abort')}>
            {action === 'abort' ? desktopText(locale, 'git_panel.aborting') : abortLabel(locale, outcome.conflict.in_progress)}
          </button>
          <button type="button" disabled={recovering} onClick={acknowledgeConflict}>
            I resolved the landing
          </button>
        </div>
      )}
      {actionError && <p role="alert">{actionError}</p>}
    </section>
  )
}

function LegacyLanding({
  client,
  taskId,
  remoteScope,
  historyGeneration,
  incognito,
  cwd,
  daemon,
  base,
  target,
  disabled,
  current,
  onChanged,
  onBusyChange,
  onResolveConflict,
  onDismiss,
  onWarning,
  showDialog,
}: Props) {
  const automatic = useContext(AutoResolveLanding)
  const remind = useContext(CommitReminder)
  const key = `goddard.one.legacy-landing:${JSON.stringify([daemon, cwd])}`
  const [state, setState] = useState<string | null>(() => {
    try {
      return localStorage.getItem(key)
    } catch {
      return 'unknown'
    }
  })
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [notice, setNotice] = useState<string | null>(null)
  const busy = useRef(false)
  useEffect(() => {
    onBusyChange(pending || !!state)
    return () => onBusyChange(false)
  }, [pending, state, onBusyChange])
  function clearState(expected = state) {
    try {
      if (localStorage.getItem(key) !== expected) throw new Error()
      localStorage.removeItem(key)
      setState(null)
      onChanged()
    } catch {
      setError('Could not update landing state.')
    }
  }
  const locale = useContext(DesktopLanguage)
  const stopped = legacyConflict(state, taskId)
  const description = stopped
    ? `Landing onto ${stopped.base} stopped on conflicts. Resolve the ${stopped.in_progress} and finish landing. ${stopped.files.join(', ')}`
    : state?.startsWith('Landing onto ')
      ? state
      : null
  async function land(merge = false) {
    if (busy.current || disabled || !current() || (merge ? !stopped : !!state)) return
    const marker = 'pending:' + crypto.randomUUID()
    try {
      if (localStorage.getItem(key) !== state) throw new Error()
      if (!merge) {
        localStorage.setItem(key, marker)
        setState(marker)
        onChanged()
      }
    } catch {
      setError('Could not save landing state.')
      return
    }
    busy.current = true
    setPending(true)
    setError(null)
    try {
      const submit = async (resolved: string | null) => {
        const response = await client.request(
          {
            type: 'workspace',
            operation: { type: 'land', cwd, base: resolved, strategy: merge ? 'merge' : 'rebase' },
          },
          taskId,
        )
        if (response.type !== 'workspace' || response.result.type !== 'land')
          throw new Error('Could not confirm the landing.')
        const outcome = response.result.outcome
        if ('landed' in outcome) void refreshLandedBase(client, cwd, outcome.landed.base)
        return outcome
      }
      let expected = state
      const outcome =
        merge && stopped
          ? await mergeLandingInstead(
              client,
              taskId,
              cwd,
              stopped,
              () => current() && localStorage.getItem(key) === expected,
              () => {
                expected = marker
                localStorage.setItem(key, expected)
                setState(expected)
              },
              submit,
            )
          : await submit(base)
      if (localStorage.getItem(key) !== marker) throw new Error('The pending landing changed.')
      if ('conflict' in outcome) {
        const record = JSON.stringify({ taskId, marker, conflict: outcome.conflict })
        localStorage.setItem(key, record)
        setState(record)
        if (automatic && current()) {
          await automatic({
            scope: { client, daemon, cwd, current, remoteOwner: remoteScope },
            target: { cwd }, landingTaskId: taskId, historyGeneration, incognito,
            panelBase: outcome.conflict.base,
            attempt: { record },
          })
          if (localStorage.getItem(key) === null) setState(null)
        }
      } else {
        clearState(marker)
        if ('landed' in outcome)
          offerLandedPush(client, { daemon, taskId, cwd, historyGeneration, incognito }, outcome.landed.base)
        if ('alreadyLanded' in outcome && current())
          remind?.({ scope: { client, daemon, cwd, current, remoteOwner: remoteScope },
            landingTaskId: taskId, historyGeneration, incognito })
        setNotice('Landing completed.')
      }
    } catch (cause) {
      setError(
        `${cause instanceof Error ? cause.message : 'Could not confirm the landing.'} Check the checkout before retrying.`,
      )
    } finally {
      busy.current = false
      setPending(false)
      onChanged()
    }
  }
  async function abort() {
    if (busy.current || !state || !current()) return
    busy.current = true
    setPending(true)
    try {
      if (localStorage.getItem(key) !== state || (state.startsWith('{') && !stopped))
        throw new Error('The pending landing changed.')
      const response = await client.request(
        { type: 'workspace', operation: { type: 'abortSync', cwd } },
        taskId,
      )
      if (response.type !== 'workspace' || response.result.type !== 'ack')
        throw new Error('Could not confirm that landing was aborted.')
      clearState()
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not abort landing.')
    } finally {
      busy.current = false
      setPending(false)
      onChanged()
    }
  }
  async function resolve() {
    if (!current() || busy.current || !description) return
    busy.current = true
    setPending(true)
    setError(null)
    try {
      if (localStorage.getItem(key) !== state) throw new Error('The pending landing changed.')
      await onResolveConflict(stopped ? landingResolutionPrompt(stopped, locale) : description)
      if (current()) onDismiss?.()
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not prepare resolution prompt.')
    } finally {
      busy.current = false
      setPending(false)
    }
  }
  useEffect(() => {
    if (!onDismiss || pending) return
    if (error) onWarning(error)
    if (error || !stopped) onDismiss()
  }, [onDismiss, onWarning, pending, error, stopped])
  const dialog = showDialog && stopped && state ? (
    <GitSyncConflict
      key={state}
      conflict={stopped}
      landing={stopped.base}
      canMerge={!disabled && stopped.in_progress === 'rebase'}
      disabled={pending}
      checkout={{
        client, cwd, local: daemon === 'local',
        current: () => {
          try {
            if (current() && localStorage.getItem(key) === state) return true
            setError('The pending landing changed.')
          } catch {
            setError('Could not read landing state.')
          }
          return false
        },
      }}
      onDismiss={onDismiss}
      onAction={(action) => {
        if (action === 'resolve') void resolve()
        else if (action === 'merge') void land(true)
        else void abort()
      }}
    />
  ) : null
  if (onDismiss) return dialog
  return (
    <section className={styles.section}>
      {dialog}
      {target && showDialog && !stopped && (
        <LandingPrompt
          key={JSON.stringify([daemon, taskId, cwd, base, target.branch, target.ahead, target.head, historyGeneration, incognito])}
          target={target}
          progress={pending ? desktopText(locale, 'git_panel.landing') : null}
          disabled={disabled || pending || !!state}
          onConfirm={() => void land()}
        />
      )}
      {(!target || !showDialog || stopped) && pending && <p role="status">{desktopText(locale, 'git_panel.landing')}</p>}
      {state && !pending && (
        <div role="alert">
          <p>
            {state.startsWith('pending') || state === 'unknown'
              ? 'The landing outcome is unknown. Check the checkout before continuing.'
              : stopped
              ? desktopText(locale, 'git_panel.land_conflict_description', { base: stopped.base }) + ' ' + conflictSummary(locale, stopped)
              : (description ?? 'Check the checkout before continuing.')}
          </p>
          {description && (
            <button
              type="button"
              onClick={() => void resolve()}
            >
              {desktopText(locale, 'git_panel.resolve_in_chat')}
            </button>
          )}
          {stopped?.in_progress === 'rebase' && (
            <button type="button" disabled={disabled} onClick={() => void land(true)}>
              {desktopText(locale, 'git_panel.merge_instead')}
            </button>
          )}
          <button type="button" onClick={() => void abort()}>
            {stopped ? abortLabel(locale, stopped.in_progress) : 'Abort landing'}
          </button>
          <button type="button" onClick={() => clearState()}>
            I checked the checkout
          </button>
        </div>
      )}
      {error && <p role="alert">{error}</p>}
      {notice && <p role="status">{notice}</p>}
    </section>
  )
}

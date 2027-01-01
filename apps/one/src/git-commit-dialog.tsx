import { gitControlShortcut, useGitReviewShortcuts } from './use-git-shortcuts'
import { GitActionIcon as Icon } from './git-action-icon'
import { AlertDialog, TextArea } from 'one/ui'
import { DesktopLanguage, desktopText } from './desktop-language'
import { useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import type { PaletteGit } from './palette-git'
import { cachedCommitSummary } from './git-suggestions'
import { watchCommitReview } from './git-commit-visit'
import { commitStatus, gitPanelFor } from './git-operation'
import { generationCatalog } from './generation-invocation'
import {
  generationLabel,
  commitAction,
  loadCommitRecovery,
  loadCommitReview,
  resumeCommitReview,
  refreshPushAvailability,
  runCommitAction,
  type CommitAction,
} from './git-dialog-actions'
import { commitBranchWarning, readPendingCommit } from './git-commit-journal'
import styles from './git-commit-dialog.style'

const actions = [
  ['generate', 'commit.generate', 'generate'],
  ['commit', 'commit.commit', 'commit'],
  ['both', 'commit.commit_and_push', null],
  ['push', 'commit.push', null],
] as const

export function GitCommitDialog({
  context,
  onClose,
}: {
  context: NonNullable<PaletteGit['commit']>
  onClose: () => void
}) {
  const locale = useContext(DesktopLanguage)
  const [review, setReview] = useState<Awaited<ReturnType<typeof loadCommitReview>> | null>(null)
  const [recovery, setRecovery] = useState<Awaited<ReturnType<typeof loadCommitRecovery>> | null>(
    null,
  )
  const [acknowledged, setAcknowledged] = useState<{
    recovery: NonNullable<typeof recovery>
    receipt: string
  } | null>(null)
  const [includeChanges, setInclude] = useState(true)
  const branchWarning = commitBranchWarning(recovery?.intent ?? null, recovery?.branch)
  const include = recovery?.intent?.includeUnstaged ?? includeChanges
  const [message, setMessage] = useState('')
  const [pending, setPending] = useState<CommitAction | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [receipt, setReceipt] = useState<string | null | undefined>(context.pendingCommit)
  const recoveryMessage = branchWarning ? '' : (recovery?.intent?.message ?? '')
  const alive = useRef(true)
  const busy = useRef(false)
  const cancelGeneration = useRef<(() => void) | null>(null)
  const input = useRef<HTMLTextAreaElement>(null)
  const { checkout, task, client } = context
  const visit = useRef<ReturnType<typeof watchCommitReview> | null>(null)
  const [expired, setExpired] = useState(false)
  useLayoutEffect(() => {
    setExpired(false)
    const owner = watchCommitReview(context, () => setExpired(true))
    visit.current = owner
    return () => {
      visit.current = null
      owner.stop()
    }
  }, [context])
  const provider = task?.provider
  const [catalog, setCatalog] = useState<{
    client: typeof client
    provider: typeof provider
    models: Awaited<ReturnType<typeof generationCatalog>>
  }>()
  const generationModels =
    catalog?.client === client && catalog.provider === provider ? catalog.models : undefined
  useEffect(() => {
    if (!provider || receipt !== null) return
    let active = true
    void generationCatalog(client, provider, () => active).then((models) => {
      if (active) setCatalog({ client, provider, models })
    })
    return () => {
      active = false
    }
  }, [client, provider, receipt])
  const shortcuts = useGitReviewShortcuts('CommitDialog', client, checkout, task?.id, review)
  const key = 'goddard.one.pending-commit:' + checkout
  useEffect(() => {
    alive.current = true
    let active = true
    input.current?.focus()
    setRecovery(null)
    setReview(null)
    const owner = visit.current
    const scope = { ...context, current: () => active && alive.current && !!owner?.current() }
    async function load() {
      try {
        if (receipt === null && acknowledged) {
          const next = await resumeCommitReview(
            scope,
            acknowledged.recovery,
            localStorage,
            acknowledged.receipt,
          )
          if (!active) return
          gitPanelFor(checkout)?.changing(false)
          setMessage(next.message)
          setInclude(next.include)
          setReview(next.review)
          input.current?.focus()
        } else if (receipt === null) {
          const data = await loadCommitReview(scope)
          if (active) setReview(data)
        } else if (receipt !== undefined) {
          const data = await loadCommitRecovery(scope, receipt, localStorage)
          if (active) setRecovery(data)
        } else if (active) {
          setError('Could not read commit state. Check local storage and try again.')
        }
      } catch (cause) {
        if (!active) return
        if (acknowledged) {
          setAcknowledged(null)
          setReceipt(readPendingCommit(key))
        }
        setError(cause instanceof Error ? cause.message : 'Could not review the commit.')
      }
    }
    void load()
    return () => {
      active = false
      alive.current = false
      cancelGeneration.current?.()
    }
  }, [context, receipt, acknowledged])
  const initialCounts = useMemo(
    () => cachedCommitSummary(client, task?.id, context.cwd),
    [client, task?.id, context.cwd],
  )
  const counts = review?.counts
  const display = counts ?? (receipt === null && !acknowledged && !expired ? initialCounts : null)
  const enabled = !expired && !pending && receipt === null && (!acknowledged || !!review)
  const changes = enabled && !!counts && (counts.has_staged || (include && counts.has_unstaged))
  function close() {
    if (!alive.current) return
    alive.current = false
    onClose()
    if (context.current()) context.restoreFocus()
  }
  async function submit(requested: CommitAction) {
    const action = commitAction(requested, message)
    if (!review || busy.current || !enabled || (action === 'push' ? !counts?.can_push : !changes))
      return
    const reviewOwner = visit.current
    const finish = alive.current && context.available() && reviewOwner?.begin(action)
    if (!reviewOwner || !finish) {
      setError('The checkout or pending Git operation changed.')
      return
    }
    busy.current = true
    const owner = gitPanelFor(checkout)
    owner?.changing(true)
    let released = false
    const release = () => {
      if (released) return
      released = true
      finish()
      owner?.changing(false)
    }
    if (action === 'generate') cancelGeneration.current = release
    setPending(action)
    setError(null)
    const active = {
      ...context,
      generationModels,
      current: () => alive.current && reviewOwner.current(),
    }
    try {
      const result = await runCommitAction(
        active,
        review,
        action,
        message,
        include,
        localStorage,
        locale,
      )
      if (result.subject !== undefined) {
        if (active.current()) {
          setMessage(result.subject)
          input.current?.focus()
        }
      } else {
        if (context.current()) {
          context.notify(result.notice)
          context.refresh(false)
        }
        if (alive.current) close()
      }
    } catch (cause) {
      const detail =
        cause instanceof Error ? cause.message : 'Could not complete the Git operation.'
      if (alive.current) {
        setError(detail)
        if (action === 'push' && active.current()) {
          const refreshed = await refreshPushAvailability(active, review, localStorage)
          if (!alive.current) return
          setReview(refreshed)
        }
        setReceipt(readPendingCommit(key))
      } else if (action !== 'generate' && context.current()) {
        context.notify(detail)
        context.refresh(true)
      }
    } finally {
      release()
      cancelGeneration.current = null
      busy.current = false
      if (alive.current) setPending(null)
    }
  }
  return (
    <AlertDialog.Root
      open
      onOpenChange={(open) => {
        if (!open) close()
      }}
    >
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop className={styles.scrim} onClick={close} />
        <AlertDialog.Popup
          className={styles.card}
          onBlur={shortcuts.reset}
          onKeyDown={(event) => {
            const shortcut = gitControlShortcut(shortcuts, event, event.target === input.current)
            if (!shortcut) return
            event.preventDefault()
            event.stopPropagation()
            if (event.repeat) return
            if (shortcut === 'dismiss') close()
            else if (shortcut === 'commit' || shortcut === 'generate') void submit(shortcut)
          }}
        >
          <AlertDialog.Title className={styles.header}>
            <Icon name="branch" />
            <span>{recovery?.branch ?? display?.branch ?? 'HEAD'}</span>
          </AlertDialog.Title>
          <TextArea
            autoFocus
            ref={input}
            className={styles.message}
            aria-label={desktopText(locale, 'commit.message')}
            placeholder={desktopText(locale, 'commit.message_placeholder')}
            value={receipt === null ? message : recoveryMessage}
            onValueChange={setMessage}
            readOnly={!enabled}
          />
          {(receipt === null || (recovery?.intent && !branchWarning)) && (
            <div className={styles.include}>
              <button
                type="button"
                className={styles.includeRow}
                role="checkbox"
                aria-checked={include}
                disabled={!enabled}
                onClick={() => {
                  setInclude(!include)
                  setError(null)
                }}
              >
                <span className={styles.includeBox}>
                  {include && <Icon name="check" size={12} />}
                </span>
                <span className={styles.includeLabel}>
                  {desktopText(locale, 'commit.include_unstaged')}
                </span>
                {display && (
                  <span className={styles.includeCounts}>
                    <span className={styles.includeAdded}>
                      +
                      {(
                        (include ? display.additions : display.staged_additions) ?? 0
                      ).toLocaleString('en-US')}
                    </span>
                    <span className={styles.includeRemoved}>
                      -
                      {(
                        (include ? display.deletions : display.staged_deletions) ?? 0
                      ).toLocaleString('en-US')}
                    </span>
                  </span>
                )}
              </button>
            </div>
          )}
          {(expired || error) && (
            <div className={styles.error} role="alert">
              {expired ? 'The checkout changed. Reopen the dialog to review it.' : error}
            </div>
          )}
          {receipt !== null && (
            <div className={styles.error}>
              <div role="status">
                {branchWarning && <p>{branchWarning}</p>}
                {recovery?.intent && !recovery.intent.push
                  ? 'The commit outcome is unknown. Check Git history before retrying.'
                  : 'Check Git history and the remote before retrying.'}
                {recovery?.intent && (
                  <p>
                    {recovery.intent.headBefore === undefined
                      ? 'The previous HEAD was not recorded.'
                      : recovery.intent.headBefore === null
                        ? 'No commit existed before this attempt.'
                        : 'Previous HEAD ' + recovery.intent.headBefore}
                  </p>
                )}
                {recovery && (
                  <p>
                    {recovery.head === undefined
                      ? 'Current HEAD unavailable.'
                      : recovery.head === null
                        ? 'This branch has no commits.'
                        : 'Current HEAD ' + recovery.head}
                    {recovery.subject && ' · ' + recovery.subject}
                  </p>
                )}
              </div>
              <button
                type="button"
                disabled={expired || pending !== null || !recovery}
                onClick={() => {
                  if (!recovery || receipt === undefined || !visit.current?.current()) return
                  setAcknowledged({ recovery, receipt })
                  setRecovery(null)
                  setMessage('')
                  setError(null)
                  setReceipt(null)
                }}
              >
                I checked the commit
              </button>
            </div>
          )}
          <div className={styles.separator} />
          <div className={styles.actions}>
            {actions.map(([kind, label, hint]) => (
              <button
                type="button"
                key={kind}
                className={styles.action}
                aria-busy={pending === kind}
                disabled={
                  kind === 'push'
                    ? !enabled || !counts?.can_push
                    : !changes || (kind !== 'generate' && !message.trim())
                }
                onClick={() => void submit(kind)}
              >
                <Icon name={pending === kind ? 'loading' : kind} />
                <span className={styles.label} aria-live="polite">
                  {desktopText(locale, pending === kind ? commitStatus[kind] : label)}
                </span>
                {hint && shortcuts.hint(hint) && <kbd>{shortcuts.hint(hint)}</kbd>}
              </button>
            ))}
          </div>
          {task && (
            <div className={styles.provider}>
              {desktopText(locale, 'commit.generates_with', {
                name: generationLabel(task, generationModels ?? [], locale),
              })}
            </div>
          )}
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}

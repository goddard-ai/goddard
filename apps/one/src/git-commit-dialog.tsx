import { GitActionIcon as Icon } from './git-action-icon'
import { AlertDialog, TextArea } from 'one/ui'
import { useEffect, useRef, useState } from 'react'
import type { PaletteGit } from './palette-git'
import { beginGitOperation, gitPanelFor } from './git-operation'
import {
  generationLabel,
  commitAction,
  commitShortcut,
  loadCommitReview,
  runCommitAction,
  type CommitAction,
} from './git-dialog-actions'
import { acknowledgeCommit, readPendingCommit } from './git-commit-journal'
import panel from './git-panel.style'
import styles from './git-commit-dialog.style'

const actions = [
  ['generate', 'Generate message', 'Generating commit message…', '⌘G'],
  ['commit', 'Commit', 'Committing…', '⌘↩'],
  ['both', 'Commit and push', 'Committing and pushing…', null],
  ['push', 'Push', 'Pushing…', null],
] as const

export function GitCommitDialog({
  context,
  onClose,
}: {
  context: NonNullable<PaletteGit['commit']>
  onClose: () => void
}) {
  const [review, setReview] = useState<Awaited<ReturnType<typeof loadCommitReview>> | null>(null)
  const [include, setInclude] = useState(true)
  const [message, setMessage] = useState('')
  const [pending, setPending] = useState<CommitAction | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [receipt, setReceipt] = useState<string | null | undefined>(context.pendingCommit)
  const alive = useRef(true)
  const busy = useRef(false)
  const cancelGeneration = useRef<(() => void) | null>(null)
  const input = useRef<HTMLTextAreaElement>(null)
  const { checkout, task } = context
  const key = 'goddard.one.pending-commit:' + checkout
  useEffect(() => {
    alive.current = true
    let active = true
    input.current?.focus()
    void loadCommitReview(context).then(
      (data) => {
        if (active) setReview(data)
      },
      (cause) => {
        if (active) setError(String(cause))
      },
    )
    return () => {
      active = false
      alive.current = false
      cancelGeneration.current?.()
    }
  }, [context])
  const counts = review?.counts
  const enabled = !pending && receipt === null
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
    const finish = context.current() && context.available() && beginGitOperation(checkout)
    if (!finish) {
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
    try {
      const result = await runCommitAction(
        { ...context, current: () => alive.current && context.current() },
        review.reviewed,
        action,
        message,
        include,
        localStorage,
      )
      if (result.subject !== undefined) {
        if (alive.current && context.current()) {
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
          onKeyDown={(event) => {
            const shortcut = commitShortcut(event, event.nativeEvent.isComposing)
            if (!shortcut) return
            event.preventDefault()
            event.stopPropagation()
            if (event.repeat) return
            if (shortcut === 'dismiss') close()
            else void submit(shortcut)
          }}
        >
          <AlertDialog.Title className={styles.header}>
            <Icon name="branch" />
            <span>{counts?.branch ?? 'HEAD'}</span>
          </AlertDialog.Title>
          <TextArea
            autoFocus
            ref={input}
            className={styles.message}
            aria-label="Commit message"
            placeholder="Commit message (leave blank to generate)…"
            value={message}
            onValueChange={setMessage}
            readOnly={!enabled}
          />
          <div className={styles.include}>
            <button
              type="button"
              className={panel.includeRow}
              role="checkbox"
              aria-checked={include}
              disabled={!enabled}
              onClick={() => setInclude(!include)}
            >
              <span className={panel.includeBox}>{include && <Icon name="check" />}</span>
              <span className={panel.includeLabel}>Include unstaged changes</span>
              <span className={panel.includeCounts}>
                <span className={panel.includeAdded}>
                  +
                  {((include ? counts?.additions : counts?.staged_additions) ?? 0).toLocaleString(
                    'en-US',
                  )}
                </span>
                <span className={panel.includeRemoved}>
                  -
                  {((include ? counts?.deletions : counts?.staged_deletions) ?? 0).toLocaleString(
                    'en-US',
                  )}
                </span>
              </span>
            </button>
          </div>
          {error && (
            <div className={styles.error} role="alert">
              {error}
            </div>
          )}
          {receipt !== null && (
            <div className={styles.error}>
              Check Git history and the remote before retrying.
              <button
                type="button"
                onClick={() => {
                  const result = acknowledgeCommit(checkout, receipt, context.current)
                  if (result.error) {
                    setReceipt(result.receipt)
                    setError(result.error)
                    return
                  }
                  gitPanelFor(checkout)?.changing(false)
                  close()
                }}
              >
                I checked the commit
              </button>
            </div>
          )}
          <div className={styles.actions}>
            {actions.map(([kind, label, status, hint]) => (
              <button
                type="button"
                key={kind}
                className={styles.action}
                disabled={
                  kind === 'push'
                    ? !enabled || !counts?.can_push
                    : !changes || (kind !== 'generate' && !message.trim())
                }
                onClick={() => void submit(kind)}
              >
                <Icon name={pending === kind ? 'loading' : kind} />
                <span>{pending === kind ? status : label}</span>
                {hint && <kbd>{hint}</kbd>}
              </button>
            ))}
          </div>
          {task && <div className={styles.provider}>Generates with {generationLabel(task)}</div>}
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}

import { AlertDialog, TextArea } from 'one/ui'
import { useEffect, useRef, useState } from 'react'
import type { PaletteGit } from './palette-git'
import { beginGitOperation, gitPanelFor, pendingGitOperation } from './git-operation'
import {
  generationLabel,
  commitAction,
  loadCommitReview,
  runCommitAction,
  type CommitAction,
} from './git-dialog-actions'
import { clearCommitIntent } from './git-commit-journal'
import panel from './git-panel.style'
import styles from './git-commit-dialog.style'

const actions = [
  ['generate', 'Generate message', 'Generating commit message…', '⌘G'],
  ['commit', 'Commit', 'Committing…', '⌘↩'],
  ['both', 'Commit and push', 'Committing and pushing…', null],
  ['push', 'Push', 'Pushing…', null],
] as const
function Icon({ name }: { name: CommitAction | 'branch' | 'check' | 'loading' }) {
  return (
    <svg
      width="15"
      height="15"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {name === 'branch' ? (
        <>
          <path d="M6 3v12m12-6a9 9 0 0 1-9 9" />
          <circle cx="18" cy="6" r="3" />
          <circle cx="6" cy="18" r="3" />
        </>
      ) : name === 'check' ? (
        <path d="M20 6 9 17l-5-5" />
      ) : name === 'generate' ? (
        <path d="M12 2c1.5 7 3 8.5 10 10-7 1.5-8.5 3-10 10-1.5-7-3-8.5-10-10 7-1.5 8.5-3 10-10Z" />
      ) : name === 'commit' ? (
        <>
          <circle cx="12" cy="12" r="4" />
          <path d="M2 12h6m8 0h6" />
        </>
      ) : name === 'loading' ? (
        <path d="M21 12a9 9 0 1 1-9-9" />
      ) : (
        <path d="M6 18a5 5 0 0 1-.5-9.93A7 7 0 0 1 19 9a4.5 4.5 0 0 1 0 9M12 22V11m-4 4 4-4 4 4" />
      )}
    </svg>
  )
}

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
  const [receipt, setReceipt] = useState(context.pendingCommit)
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
  const enabled = !pending && !receipt
  const changes = enabled && !!counts && (counts.has_staged || (include && counts.has_unstaged))
  function close() {
    alive.current = false
    onClose()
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
        setReceipt(localStorage.getItem(key))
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
            if (event.key === 'Escape') {
              event.preventDefault()
              event.stopPropagation()
              close()
              return
            }
            if (
              !event.metaKey ||
              event.altKey ||
              event.shiftKey ||
              event.ctrlKey ||
              event.nativeEvent.isComposing
            )
              return
            if (event.key !== 'Enter' && event.key.toLowerCase() !== 'g') return
            event.preventDefault()
            event.stopPropagation()
            if (!event.repeat) void submit(event.key === 'Enter' ? 'commit' : 'generate')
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
          {receipt && (
            <div className={styles.error}>
              Check Git history and the remote before retrying.
              <button
                type="button"
                onClick={() => {
                  if (clearCommitIntent(localStorage, key, receipt)) {
                    if (!pendingGitOperation(checkout)) gitPanelFor(checkout)?.changing(false)
                    close()
                  } else setError('The pending commit changed. Reopen Git to review it.')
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

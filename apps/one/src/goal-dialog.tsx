import type { GoalOperation } from '@waku/client'
import { AlertDialog, TextArea } from 'one/ui'
import { useRef, useState } from 'react'
import {
  dispatchGoal,
  goalStatus,
  goalUsage,
  saveObjective,
  terminalGoal,
  type GoalEditor,
} from './goal-command'
import styles from './goal-dialog.style'

const labels = {
  active: 'Active',
  paused: 'Paused',
  blocked: 'Stalled',
  usageLimited: 'Usage limited',
  budgetLimited: 'Budget exhausted',
  complete: 'Complete',
}
const paths = {
  target:
    'M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0 M18 12a6 6 0 1 1-12 0 6 6 0 0 1 12 0 M14 12a2 2 0 1 1-4 0 2 2 0 0 1 4 0',
  save: 'M20 6 9 17l-5-5',
  pause: 'M5 5h14v14H5z',
  resume: 'M12 20V4m-7 7 7-7 7 7',
  clear: 'M3 6h18M9 6V3h6v3M5 6l1 15h12l1-15M10 10v7m4-7v7',
}
export function GoalIcon({ name, size = 15 }: { name: keyof typeof paths; size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinejoin="round"
      strokeLinecap="round"
      aria-hidden="true"
    >
      <path d={paths[name]} />
    </svg>
  )
}

export function GoalDialog({ editor, onClose }: { editor: GoalEditor; onClose: () => void }) {
  const { goal, replace } = editor
  const [text, setText] = useState(editor.objective)
  const [error, setError] = useState('')
  const [pending, setPending] = useState(false)
  const active = useRef(false)
  const pause = goal?.status === 'active'
  const canSave = !pending && !!text.trim()
  function close() {
    if (!active.current) onClose()
  }
  async function apply(operation: GoalOperation) {
    if (active.current) return
    active.current = true
    setPending(true)
    setError('')
    try {
      await dispatchGoal(editor, operation)
      onClose()
    } catch (cause) {
      active.current = false
      setPending(false)
      setError(cause instanceof Error ? cause.message : 'Could not change the goal.')
    }
  }
  function save() {
    if (canSave) void apply(saveObjective(goal, text, replace))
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
            if (event.nativeEvent.isComposing) return
            if (
              event.key === 'Escape' ||
              (event.key === 'Enter' &&
                (event.metaKey || event.ctrlKey) &&
                !event.shiftKey &&
                !event.altKey)
            ) {
              event.preventDefault()
              event.stopPropagation()
              if (!event.repeat) {
                if (event.key === 'Escape') close()
                else save()
              }
            }
          }}
        >
          <AlertDialog.Title className={styles.header}>
            <GoalIcon name="target" />
            Goal
            {goal && (
              <>
                <span className={styles.status} data-status={goal.status}>
                  {labels[goal.status]}
                </span>
                <span className={styles.usage}>{goalUsage(goal)}</span>
              </>
            )}
          </AlertDialog.Title>
          <TextArea
            autoFocus
            className={styles.message}
            aria-label="Goal"
            placeholder="What should this task keep working toward?"
            value={text}
            onValueChange={setText}
            readOnly={pending}
          />
          {replace && (
            <div className={styles.notice}>
              Saving replaces the current goal and restarts its progress.
            </div>
          )}
          {error && (
            <div className={styles.error} role="alert">
              {error}
            </div>
          )}
          <div className={styles.include} />
          <div className={styles.actions}>
            <button type="button" className={styles.action} disabled={!canSave} onClick={save}>
              <GoalIcon name="save" />
              {replace ? 'Replace goal' : goal ? 'Save goal' : 'Set goal'}
              <kbd>⌘↩</kbd>
            </button>
            {goal && !replace && !terminalGoal(goal) && (
              <button
                type="button"
                className={styles.action}
                disabled={pending}
                onClick={() => void apply(goalStatus(pause ? 'paused' : 'active'))}
              >
                <GoalIcon name={pause ? 'pause' : 'resume'} />
                {pause ? 'Pause goal' : 'Resume goal'}
              </button>
            )}
            {goal && !replace && (
              <button
                type="button"
                className={styles.action}
                disabled={pending}
                onClick={() => void apply({ kind: 'clear' })}
              >
                <GoalIcon name="clear" />
                Clear goal
              </button>
            )}
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}

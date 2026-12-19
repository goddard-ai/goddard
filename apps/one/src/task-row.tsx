import type { AgentSession } from '@waku/client'
import { ContextMenu, Input } from 'one/ui'
import { useRef, useState } from 'react'
import { TaskStatus, taskStatusLabel } from './task-status'
import styles from './desktop-home.style'

export function taskTitle(title: string, automaticTitle: string | null | undefined) {
  const explicitTitle = title.trim()
  if (explicitTitle && explicitTitle !== 'New task') return explicitTitle
  return automaticTitle?.trim() || 'New Task'
}

export function TaskRow({
  task,
  selected,
  batchSelected,
  remote,
  targetCount = 1,
  allPinned,
  onBatchSelect,
  onShiftPin,
  unread,
  onSelect,
  onRename,
  onCopyDirectory,
  onArchive,
  onMarkUnread,
  onTogglePin,
  pinPending,
  dormant,
  onRestore,
  relatedAbove = false,
  relatedBelow = false,
}: {
  task: AgentSession
  selected: boolean
  remote?: { name: string; status: string | null; showHost?: boolean }
  batchSelected?: boolean
  targetCount?: number
  allPinned?: boolean
  onBatchSelect?: (range: boolean) => void
  onShiftPin?: () => void
  unread: boolean
  onSelect: () => void
  onRename: (title: string) => Promise<void>
  onCopyDirectory: () => void
  onArchive?: () => void
  onMarkUnread?: () => void
  onTogglePin?: () => void
  pinPending?: boolean
  dormant?: boolean
  onRestore?: () => void
  relatedAbove?: boolean
  relatedBelow?: boolean
}) {
  const title = taskTitle(task.title, task.auto_title)
  const landed = task.work_activity?.landed ?? false
  const landConflict = task.work_activity?.land_conflict != null
  const status = taskStatusLabel(task.status, unread, landed, landConflict)
  const [editing, setEditing] = useState(false)
  const [value, setValue] = useState('')
  const [saving, setSaving] = useState(false)
  const [renameError, setRenameError] = useState<string | null>(null)
  const savingRef = useRef(false)
  const cancelledRef = useRef(false)
  function beginRename() {
    if (task.boss_managed || remote?.status) return
    cancelledRef.current = false
    setValue(title)
    setRenameError(null)
    setEditing(true)
  }
  async function commitRename() {
    if (savingRef.current || cancelledRef.current) return
    const next = value.trim()
    if (!next || next === task.title) {
      setEditing(false)
      return
    }
    savingRef.current = true
    setSaving(true)
    setRenameError(null)
    try {
      await onRename(next)
      setEditing(false)
    } catch (cause) {
      setRenameError(cause instanceof Error ? cause.message : 'Could not rename the task.')
    } finally {
      savingRef.current = false
      setSaving(false)
    }
  }
  if (editing)
    return (
      <div className={`task-row ${styles.taskRow}`}>
        <Input
          className={styles.renameInput}
          aria-label="Task title"
          autoFocus
          value={value}
          disabled={saving}
          onValueChange={setValue}
          onBlur={() => void commitRename()}
          onKeyDown={(event) => {
            if (event.key === 'Escape') {
              event.stopPropagation()
              cancelledRef.current = true
              setEditing(false)
            } else if (event.key === 'Enter') {
              event.preventDefault()
              void commitRename()
            }
          }}
        />
        <TaskStatus
          status={task.status}
          unread={unread}
          landed={landed}
          landConflict={landConflict}
        />
        {renameError && <span role="alert">{renameError}</span>}
      </div>
    )
  return (
    <ContextMenu.Root>
      <ContextMenu.Trigger>
        <button
          type="button"
          className={`task-row ${styles.taskRow}`}
          data-testid="task-row"
          aria-pressed={batchSelected}
          aria-current={selected ? 'true' : undefined}
          aria-label={[title, remote?.name, remote?.status ?? status].filter(Boolean).join(', ')}
          onClick={(event) => {
            if (event.metaKey && onBatchSelect) return onBatchSelect(event.shiftKey)
            if (event.shiftKey && onShiftPin) return onShiftPin()
            onSelect()
            if (event.detail === 2) beginRename()
          }}
          onKeyDown={(event) => {
            if (onBatchSelect && event.metaKey && (event.key === 'Enter' || event.key === ' ')) {
              event.preventDefault()
              onBatchSelect(event.shiftKey)
            } else if (event.key === 'F2') {
              event.preventDefault()
              beginRename()
            }
          }}
        >
          {(relatedAbove || relatedBelow) && (
            <span
              aria-hidden="true"
              className={`${styles.relatedLine} ${relatedAbove ? styles.relatedAbove : styles.relatedTopEnd} ${relatedBelow ? styles.relatedBelow : styles.relatedBottomEnd}`}
            />
          )}
          <span className={styles.taskTitle}>
            {title}
            {remote?.showHost
              ? ' · ' + remote.name + (remote.status ? ' · ' + remote.status : '')
              : ''}
          </span>
          <TaskStatus
            status={task.status}
            unread={unread}
            landed={landed}
            landConflict={landConflict}
          />
        </button>
      </ContextMenu.Trigger>
      <ContextMenu.Popup className={styles.taskMenu}>
        <ContextMenu.Item
          className={styles.taskMenuItem}
          onClick={beginRename}
          disabled={!!task.boss_managed || !!remote?.status}
        >
          <svg
            width="14"
            height="14"
            viewBox="0 0 14 14"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.2"
            strokeLinecap="round"
            aria-hidden="true"
          >
            <g transform="translate(1.7999 1.7996)">
              <path d="M9.97067244,2.50249341 C10.5431945,1.93011496 10.5433109,1.00198974 9.97093243,0.4294677 C9.39855399,-0.14305434 8.47042877,-0.143170755 7.89790672,0.429207679 L0.957833635,7.3708408 C0.837097052,7.49122357 0.747808099,7.63944323 0.6978279,7.80245032 L0.010892747,10.0655402 C-0.0164882603,10.1571638 0.00863515559,10.2564227 0.0763082152,10.3239872 C0.143981275,10.3915516 0.243280439,10.4165155 0.334859893,10.3889874 L2.59846982,9.70257223 C2.76132138,9.65304179 2.90952676,9.56429712 3.03007935,9.44412653 L9.97067244,2.50249341 Z" />
              <line x1="6.76012162" y1="1.56023263" x2="8.84016751" y2="3.64027851" />
            </g>
          </svg>
          Rename
        </ContextMenu.Item>
        {onTogglePin && (
          <ContextMenu.Item
            className={styles.taskMenuItem}
            onClick={onTogglePin}
            disabled={pinPending}
          >
            <svg
              width="14"
              height="14"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <path d="M12 17v5" />
              {allPinned ? (
                <>
                  <path d="M15 9.34V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H7.89" />
                  <path d="m2 2 20 20" />
                  <path d="M9 9v1.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h11" />
                </>
              ) : (
                <path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z" />
              )}
            </svg>
            {allPinned ? 'Unpin' : 'Pin'}
            {targetCount > 1 ? ` ${targetCount} tasks` : ''}
          </ContextMenu.Item>
        )}
        {dormant && (
          <ContextMenu.Item
            className={styles.taskMenuItem}
            onClick={onRestore}
            disabled={pinPending}
          >
            <svg
              width="14"
              height="14"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8" />
              <path d="M21 3v5h-5" />
            </svg>
            Restore
          </ContextMenu.Item>
        )}
        {onMarkUnread && (
          <ContextMenu.Item className={styles.taskMenuItem} onClick={onMarkUnread}>
            <svg
              width="14"
              height="14"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <path d="m2 2 20 20" />
              <path d="M6.71 6.71C4.83 7.85 3.34 9.67 2.5 12c1.73 4.39 5.42 7 9.5 7 1.66 0 3.24-.43 4.62-1.21" />
              <path d="M10.73 5.08A9.72 9.72 0 0 1 12 5c4.08 0 7.77 2.61 9.5 7a11.2 11.2 0 0 1-1.8 3.06" />
              <path d="M14.12 14.12a3 3 0 1 1-4.24-4.24" />
            </svg>
            {targetCount > 1 ? `Mark ${targetCount} tasks as unread` : 'Mark as unread'}
          </ContextMenu.Item>
        )}
        <ContextMenu.Item className={styles.taskMenuItem} onClick={onCopyDirectory}>
          <svg
            width="14"
            height="14"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            aria-hidden="true"
          >
            <rect width="14" height="14" x="8" y="8" rx="2" />
            <path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2" />
          </svg>
          Copy working directory
        </ContextMenu.Item>
        {onArchive && (
          <ContextMenu.Item className={styles.taskMenuItem} onClick={onArchive}>
            <svg
              width="14"
              height="14"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <rect x="3" y="3" width="18" height="5" rx="1" />
              <path d="M5 8v11a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8M10 12h4" />
            </svg>
            {targetCount > 1 ? `Archive ${targetCount} tasks` : 'Archive'}
          </ContextMenu.Item>
        )}
      </ContextMenu.Popup>
    </ContextMenu.Root>
  )
}

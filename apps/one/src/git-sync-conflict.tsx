import { AlertDialog } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useEffect, useRef, useState } from 'react'
import { validGitPath } from './git-reveal'
import panel from './git-panel.style'
import styles from './git-sync-conflict.style'

const FileLink = createButton(() => styles.file)
const Secondary = createButton(() => panel.cancel)
const Primary = createButton(() => panel.confirm)

export function GitSyncConflict({
  conflict,
  destination,
  landing,
  resolvingBase,
  canMerge,
  disabled,
  onFile,
  onAction,
  onDismiss,
}: {
  conflict: { in_progress: 'merge' | 'rebase'; files: string[] }
  destination?: string
  landing?: string
  resolvingBase?: boolean
  canMerge: boolean
  disabled: boolean
  onFile: (path: string) => void
  onDismiss?: () => void
  onAction: (action: 'abort' | 'merge' | 'resolve') => void
}) {
  const [open, setOpen] = useState(true)
  const card = useRef<HTMLDivElement>(null)
  useEffect(() => {
    card.current?.focus()
  }, [])
  const rebase = conflict.in_progress === 'rebase'
  function dismiss() {
    setOpen(false)
    onDismiss?.()
  }
  function choose(action: 'abort' | 'merge' | 'resolve') {
    if (disabled) return
    setOpen(false)
    onAction(action)
  }

  return (
    <AlertDialog.Root open={open} onOpenChange={(next) => { if (!next) dismiss() }}>
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop />
        <AlertDialog.Popup
          ref={card}
          tabIndex={0}
          className={panel.confirmCard}
          onKeyDown={(event) => {
            if (event.defaultPrevented || event.nativeEvent.isComposing) return
            if (event.key === 'Escape') {
              event.preventDefault()
              event.stopPropagation()
              dismiss()
              return
            }
            if (event.key !== 'Enter' || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey ||
                (event.target as HTMLElement).closest('button')) return
            event.preventDefault()
            event.stopPropagation()
            if (!event.repeat) choose('resolve')
          }}
        >
          <AlertDialog.Title className={panel.confirmTitle}>
            {rebase ? 'Rebase stopped on conflicts' : 'Merge stopped on conflicts'}
          </AlertDialog.Title>
          <AlertDialog.Description className={panel.confirmText}>
            {resolvingBase
              ? 'Resolve in chat again to finish saving the base branch and preparing the draft.'
              : landing
              ? `Landing onto ${landing} stopped midway — the conflicts are still in the working tree.`
              : destination
              ? `Rebasing onto ${destination} stopped midway — the conflicts are still in the working tree.`
              : 'Pulling stopped midway through — the conflicts are still in the working tree.'}
          </AlertDialog.Description>
          {conflict.files.length > 0 && (
            <div className={styles.files}>
              {conflict.files.map((path) => (
                <FileLink key={path} disabled={disabled || !validGitPath(path)} onClick={() => onFile(path)}>
                  {path}
                </FileLink>
              ))}
            </div>
          )}
          <div className={panel.confirmActions}>
            {!resolvingBase && (
              <Secondary disabled={disabled} onClick={() => choose('abort')}>
                {rebase ? 'Abort rebase' : 'Abort merge'}
              </Secondary>
            )}
            <div className={styles.spacer} />
            {canMerge && (
              <Secondary disabled={disabled} onClick={() => choose('merge')}>Merge instead</Secondary>
            )}
            <Primary disabled={disabled} onClick={() => choose('resolve')}>Resolve in chat</Primary>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}

import { abortLabel, conflictDescription, retryBaseDraft } from './git-conflict-text'
import { DesktopLanguage, desktopText } from './desktop-language'
import { useGitModalKeys } from './use-git-shortcuts'
import { AlertDialog } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { useContext, useEffect, useRef, useState } from 'react'
import { ReviewLinks, ReviewFileLink } from './git-review-links'
import { validGitPath } from './git-reveal'
import type { WakuClient } from '@waku/client'
import panel from './git-panel.style'
import styles from './git-sync-conflict.style'

const Secondary = createButton(() => panel.cancel)
const Primary = createButton(() => panel.confirm)

export function GitSyncConflict({
  conflict,
  destination,
  landing,
  resolvingBase,
  canMerge,
  disabled,
  checkout,
  onAction,
  onDismiss,
}: {
  conflict: { in_progress: 'merge' | 'rebase'; files: string[] }
  destination?: string
  landing?: string
  resolvingBase?: boolean
  canMerge: boolean
  disabled: boolean
  checkout: { client: WakuClient; cwd: string; local: boolean; current: () => boolean }
  onDismiss?: () => void
  onAction: (action: 'abort' | 'merge' | 'resolve') => void
}) {
  const locale = useContext(DesktopLanguage)
  const source = landing ? { landing } : destination ? { destination } : undefined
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

  const keys = useGitModalKeys(
    JSON.stringify([destination, landing, conflict.in_progress, conflict.files]),
    dismiss,
    () => choose('resolve'),
  )
  return (
    <AlertDialog.Root
      open={open}
      onOpenChange={(next) => {
        if (!next) dismiss()
      }}
    >
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop />
        <AlertDialog.Popup ref={card} tabIndex={0} className={panel.confirmCard} {...keys}>
          <AlertDialog.Title className={panel.confirmTitle}>
            {desktopText(locale, rebase ? 'git_panel.rebase_conflict' : 'git_panel.merge_conflict')}
          </AlertDialog.Title>
          <AlertDialog.Description className={panel.confirmText}>
            {resolvingBase ? retryBaseDraft[locale] : conflictDescription(locale, source)}
          </AlertDialog.Description>
          {open && conflict.files.length > 0 && (
            <ReviewLinks {...checkout} current={() => !disabled && checkout.current()}>
              <div className={styles.files}>
                {conflict.files.map((path) => (
                  <div className={styles.file} key={path}>
                    <ReviewFileLink
                      file={{ path, label: path }}
                      disabled={disabled || !validGitPath(path)}
                    />
                  </div>
                ))}
              </div>
            </ReviewLinks>
          )}
          <div className={panel.confirmActions}>
            {!resolvingBase && (
              <Secondary disabled={disabled} onClick={() => choose('abort')}>
                {abortLabel(locale, conflict.in_progress)}
              </Secondary>
            )}
            <div className={styles.spacer} />
            {rebase && !resolvingBase && canMerge && (
              <Secondary disabled={disabled} onClick={() => choose('merge')}>
                {desktopText(locale, 'git_panel.merge_instead')}
              </Secondary>
            )}
            <Primary disabled={disabled} onClick={() => choose('resolve')}>
              {desktopText(locale, 'git_panel.resolve_in_chat')}
            </Primary>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}

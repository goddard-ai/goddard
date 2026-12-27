import { One } from 'one'
import { ContextMenu } from 'one/ui'
import { useMemo, useState, type ReactElement } from 'react'
import { searchUrl } from './browser-tabs'
import { messageCode } from './message-copy'
import styles from './workspace-menu.style'

export function MessageMenu({
  children,
  selection,
  text,
  onCompose,
  onRewind,
  onFork,
  forking,
}: {
  children: ReactElement
  selection?: () => string
  text?: string
  onCompose?: (text: string) => void
  onRewind?: () => void
  onFork?: () => void
  forking: boolean
}) {
  const code = useMemo(() => messageCode(text ?? ''), [text])
  const [error, setError] = useState('')
  // Keep the trigger mounted even on partial rows. Adding a wrapper when
  // selection becomes available would remount the selected text.
  async function copy(value: string) {
    try {
      setError((await One.Clipboard.setString(value)) ? '' : 'Could not copy.')
    } catch {
      setError('Could not copy.')
    }
  }
  return (
    <ContextMenu.Root>
      <ContextMenu.Trigger>{children}</ContextMenu.Trigger>
      <ContextMenu.Popup className={styles.menu}>
        {selection && (
          <ContextMenu.Item
            className={styles.menuItem}
            onClick={() => {
              const value = selection()
              if (value) void copy(value)
            }}
          >
            Copy Selection
          </ContextMenu.Item>
        )}
        {selection && (
          <ContextMenu.Item
            className={styles.menuItem}
            onClick={() => {
              const value = selection()
              if (!value) return
              setError('')
              void One.Linking.open(searchUrl(value)).catch(() =>
                setError('Could not open search.'),
              )
            }}
          >
            Search with Google
          </ContextMenu.Item>
        )}
        {!!text && (
          <ContextMenu.Item className={styles.menuItem} onClick={() => void copy(text)}>
            Copy Message
          </ContextMenu.Item>
        )}
        {!!text && onCompose && !onRewind && (
          <ContextMenu.Item
            className={styles.menuItem}
            onClick={() => {
              try {
                onCompose(text)
                setError('')
              } catch {
                setError('Could not copy to composer.')
              }
            }}
          >
            Copy to Composer
          </ContextMenu.Item>
        )}
        {!!code && (
          <ContextMenu.Item className={styles.menuItem} onClick={() => void copy(code)}>
            Copy Code
          </ContextMenu.Item>
        )}
        {!!text && (onRewind || onFork) && (
          <ContextMenu.Separator className={styles.menuSeparator} />
        )}
        {onRewind && (
          <ContextMenu.Item className={styles.menuItem} onClick={onRewind}>
            Revert to Here
          </ContextMenu.Item>
        )}
        {onFork && (
          <ContextMenu.Item className={styles.menuItem} disabled={forking} onClick={onFork}>
            {forking ? 'Forking Task…' : 'Fork Task'}
          </ContextMenu.Item>
        )}
      </ContextMenu.Popup>
      {!!error && <span role="alert">{error}</span>}
    </ContextMenu.Root>
  )
}

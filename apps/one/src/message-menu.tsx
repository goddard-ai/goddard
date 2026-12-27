import { One } from 'one'
import { ContextMenu } from 'one/ui'
import { useContext, useMemo, useState, type ReactElement } from 'react'
import { FriendMessages } from './friend-message-provider'
import { searchUrl } from './browser-tabs'
import { messageCode } from './message-copy'
import styles from './workspace-menu.style'

export function MessageMenu({
  children,
  assistant,
  selection,
  text,
  onCompose,
  onRewind,
  onFork,
  forking,
}: {
  children: ReactElement
  assistant: boolean
  selection?: () => string
  text?: string
  onCompose?: (text: string) => void
  onRewind?: () => void
  onFork?: () => void
  forking: boolean
}) {
  const friends = useContext(FriendMessages)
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
        {assistant && !!text && friends && (
          <>
            <ContextMenu.Separator className={styles.menuSeparator} />
            <ContextMenu.SubmenuRoot>
              <ContextMenu.SubmenuTrigger className={styles.menuItem}>
                Send to Friend
                <svg
                  className={styles.submenuArrow}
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
                  <path d="m9 6 6 6-6 6" />
                </svg>
              </ContextMenu.SubmenuTrigger>
              <ContextMenu.Popup className={styles.menu}>
                {friends.recipients.map((friend) => (
                  <ContextMenu.Item
                    key={friend.nodeId}
                    className={styles.menuItem}
                    onClick={() => friends.choose(friend, text)}
                  >
                    {friend.name}
                  </ContextMenu.Item>
                ))}
              </ContextMenu.Popup>
            </ContextMenu.SubmenuRoot>
          </>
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

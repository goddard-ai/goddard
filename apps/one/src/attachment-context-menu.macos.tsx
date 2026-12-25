import { ContextMenu } from 'one/ui'
import { useState, type ReactNode } from 'react'
import { revealWorkspacePath } from './workspace-tree-actions.macos'
import styles from './workspace-menu.style'

export function AttachmentContextMenu({ path, canReveal, children }: {
  path: string
  canReveal: boolean
  children: ReactNode
}) {
  const [failed, setFailed] = useState(false)
  const revealable = canReveal && path.startsWith('/') && !path.includes('\0')
  return (
    <ContextMenu.Root>
      <ContextMenu.Trigger>{children}</ContextMenu.Trigger>
      <ContextMenu.Popup className={styles.menu}>
        <ContextMenu.Item
          className={styles.menuItem}
          disabled={!revealable}
          onClick={() => {
            if (!revealable) return
            try {
              revealWorkspacePath(path)
              setFailed(false)
            } catch {
              setFailed(true)
            }
          }}
        >
          Reveal in Finder
        </ContextMenu.Item>
      </ContextMenu.Popup>
      {failed && <span role="status">Could not reveal attachment.</span>}
    </ContextMenu.Root>
  )
}

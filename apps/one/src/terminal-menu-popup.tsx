import { useState } from 'react'
import { KeyboardMenuPopup } from './git-row-menu'
import type { terminalMenu } from './terminal-menu'
import styles from './terminal-menu-popup.style'

export function TerminalMenuPopup({
  menu,
  close,
}: {
  menu: NonNullable<ReturnType<typeof terminalMenu>>
  close: (restore: boolean) => void
}) {
  const [anchor, setAnchor] = useState<HTMLDivElement | null>(null)
  return (
    <>
      <div ref={setAnchor} className={styles.anchor} style={{ left: menu.x, top: menu.y }} />
      {anchor && (
        <KeyboardMenuPopup
          anchor={anchor}
          label={menu.label}
          actions={menu.actions}
          close={close}
        />
      )}
    </>
  )
}

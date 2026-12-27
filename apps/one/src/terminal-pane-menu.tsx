import { useContext } from 'react'
import { DesktopLanguage, desktopText } from './desktop-language'
import { Menu } from 'one/ui'
import styles from './desktop-home.style'
import paneStyles from './terminal-pane-menu.style'

export function TerminalPaneMenu({
  split,
  grouped,
  full,
  maximized,
  standalone,
  toggle,
  moveOut,
  unsplit,
}: {
  split: (down: boolean) => void
  grouped: boolean
  full: boolean
  maximized: boolean
  standalone: boolean
  toggle: () => void
  moveOut: () => void
  unsplit: () => void
}) {
  const locale = useContext(DesktopLanguage)
  return (
    <Menu.Root>
      <Menu.Trigger
        aria-label={desktopText(locale, 'terminal.actions')}
        className={paneStyles.trigger}
      >
        <svg width="13" height="13" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
          <circle cx="12" cy="5" r="2" />
          <circle cx="12" cy="12" r="2" />
          <circle cx="12" cy="19" r="2" />
        </svg>
      </Menu.Trigger>
      <Menu.Popup className={styles.taskMenu}>
        <Menu.Item className={styles.taskMenuItem} disabled={full} onClick={() => split(false)}>
          {desktopText(locale, 'terminal.split_right')}
        </Menu.Item>
        <Menu.Item className={styles.taskMenuItem} disabled={full} onClick={() => split(true)}>
          {desktopText(locale, 'terminal.split_down')}
        </Menu.Item>
        <Menu.Item className={styles.taskMenuItem} onClick={toggle}>
          {desktopText(
            locale,
            standalone && !grouped
              ? 'terminal.minimize'
              : maximized
                ? 'terminal.restore'
                : 'terminal.maximize',
          )}
        </Menu.Item>
        {grouped && (
          <Menu.Item className={styles.taskMenuItem} onClick={moveOut}>
            {desktopText(locale, 'terminal.move_pane_out')}
          </Menu.Item>
        )}
        {grouped && (
          <Menu.Item className={styles.taskMenuItem} onClick={unsplit}>
            {desktopText(locale, 'terminal.unsplit_group')}
          </Menu.Item>
        )}
      </Menu.Popup>
    </Menu.Root>
  )
}

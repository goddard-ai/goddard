import { appearanceIcons } from './appearance-icons'
import { GitActionIcon } from './git-action-icon'
import { ContextMenu, Popover } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { Fragment, useEffect, useRef, useState, type ReactElement, type ReactNode } from 'react'
import { opensRowMenu, rowMenuIndex } from './git-row-menu-keys'
import styles from './git-row-menu.style'

export type GitRowAction = {
  label: string
  run: () => void
  disabled?: boolean
  separatorBefore?: boolean
  icon?: ReactNode
  shortcut?: string
  checked?: boolean
}

const Item = createButton(() => styles.keyboardItem)

export type GitMenuEntry =
  | GitRowAction
  | {
      label: string
      submenu: GitRowAction[]
      keyboard: GitRowAction[]
    }

type MenuProps<T = GitRowAction> = {
  children: ReactElement
  label: string
  actions: T[]
  onOpenChange?: (visible: boolean) => void
}

export function GitRowMenu({ children, label, actions, onOpenChange }: MenuProps<GitMenuEntry>) {
  const keyboard = actions.flatMap((action) => ('submenu' in action ? action.keyboard : [action]))
  return (
    <KeyboardRowMenu label={label} actions={keyboard} onOpenChange={onOpenChange}>
      <ContextMenu.Root onOpenChange={onOpenChange}>
        <ContextMenu.Trigger>{children}</ContextMenu.Trigger>
        <ContextMenu.Popup className={styles.menu}>
          {actions.map((action) =>
            'submenu' in action ? (
              <ContextMenu.SubmenuRoot key={action.label}>
                <ContextMenu.SubmenuTrigger className={styles.item}>
                  {action.label}
                  <span className={styles.shortcut}>{appearanceIcons.chevron(14)}</span>
                </ContextMenu.SubmenuTrigger>
                <ContextMenu.Popup className={styles.menu}>
                  {action.submenu.map((item) => (
                    <ContextMenu.Item
                      key={item.label}
                      label={item.label}
                      className={styles.item}
                      disabled={item.disabled}
                      onClick={item.run}
                    >
                      {item.icon}
                      {item.label}
                    </ContextMenu.Item>
                  ))}
                </ContextMenu.Popup>
              </ContextMenu.SubmenuRoot>
            ) : (
              <Fragment key={action.label}>
                {action.separatorBefore && <ContextMenu.Separator className={styles.separator} />}
                <ContextMenu.Item
                  className={styles.item}
                  disabled={action.disabled}
                  onClick={action.run}
                >
                  {action.icon}
                  {action.label}
                </ContextMenu.Item>
              </Fragment>
            ),
          )}
        </ContextMenu.Popup>
      </ContextMenu.Root>
    </KeyboardRowMenu>
  )
}

export function KeyboardRowMenu({ children, label, actions, onOpenChange }: MenuProps) {
  const [anchor, setAnchor] = useState<HTMLElement | null>(null)
  const first = rowMenuIndex(actions, -1, 'Home')

  function close(restore: boolean) {
    setAnchor(null)
    onOpenChange?.(false)
    if (restore && anchor && document.body?.contains(anchor)) anchor.focus()
  }

  return (
    <>
      <div
        className={styles.trigger}
        onKeyDown={(event) => {
          // One's web trigger handles this first. The native context menu only
          // exposes pointer activation, so handle unclaimed keyboard requests here.
          if (!opensRowMenu(event, event.nativeEvent.isComposing) || first === null) return
          const target = (event.target as HTMLElement).closest('button')
          if (!target || !event.currentTarget.contains(target)) return
          event.preventDefault()
          event.stopPropagation()
          if (event.repeat || anchor) return
          setAnchor(target)
          onOpenChange?.(true)
        }}
      >
        {children}
      </div>
      {anchor && <KeyboardMenuPopup anchor={anchor} label={label} actions={actions} close={close} />}
    </>
  )
}

export function KeyboardMenuPopup({
  anchor,
  label,
  actions,
  close,
  align = 'start',
}: {
  align?: 'start' | 'end'
  anchor: HTMLElement
  label: string
  actions: GitRowAction[]
  close: (restore: boolean) => void
}) {
  const buttons = useRef<(HTMLButtonElement | null)[]>([])
  const first = rowMenuIndex(actions, -1, 'Home')
  // Some file links discover installed apps only after the menu is requested.
  const firstLabel = first === null ? undefined : actions[first]?.label
  useEffect(() => {
    if (first === null) return
    const frame = requestAnimationFrame(() => buttons.current[first]?.focus())
    return () => cancelAnimationFrame(frame)
  }, [anchor, first, firstLabel])

  return (
    <Popover.Root
      open
      anchor={anchor}
      onOpenChange={(open, details) => {
        if (!open) close(details.reason === 'escape-key')
      }}
    >
      <Popover.Popup
        role="menu"
        aria-label={label}
        className={styles.menu}
        side="bottom"
        align={align}
        sideOffset={4}
        onKeyDown={(event) => {
          event.stopPropagation()
          if (event.nativeEvent.isComposing) return
          if (event.repeat && (event.key === 'Enter' || event.key === ' ')) {
            event.preventDefault()
            return
          }
          if (event.key === 'Escape' || event.key === 'Tab') {
            event.preventDefault()
            close(true)
            return
          }
          const current = buttons.current.indexOf(event.target as HTMLButtonElement)
          const next = rowMenuIndex(actions, current, event.key)
          if (next !== null) {
            event.preventDefault()
            buttons.current[next]?.focus()
          }
        }}
      >
        {actions.map((action, index) => (
          <Fragment key={action.label}>
            {action.separatorBefore && <div role="separator" className={styles.separator} />}
            <Item
              ref={(node) => {
                buttons.current[index] = node
              }}
              type="button"
              role={action.checked === undefined ? 'menuitem' : 'menuitemradio'}
              aria-checked={action.checked}
              tabIndex={-1}
              disabled={action.disabled}
              onClick={() => {
                if (action.disabled) return
                close(true)
                action.run()
              }}
            >
              {action.icon}
              {action.label}
              {action.checked && (
                <span className={styles.shortcut}>
                  <GitActionIcon name="check" size={14} />
                </span>
              )}
              {action.shortcut && <span className={styles.shortcut}>{action.shortcut}</span>}
            </Item>
          </Fragment>
        ))}
      </Popover.Popup>
    </Popover.Root>
  )
}

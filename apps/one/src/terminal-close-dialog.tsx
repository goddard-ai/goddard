import { useContext, useEffect, useMemo, useState } from 'react'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import { terminalCloseBindings, terminalCloseMatcher } from './terminal-shortcuts'
import { DesktopLanguage, desktopText } from './desktop-language'
import { AlertDialog } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import styles from './terminal-close-dialog.style'

const Action = createButton(styles.action)

export function TerminalCloseDialog({
  targets,
  title,
  running,
  confirm,
  cancel,
}: {
  targets: readonly string[] | null
  title?: string
  running: boolean
  confirm: () => void
  cancel: () => void
}) {
  const count = targets?.length ?? 0
  const [bindings, setBindings] = useState<ReturnType<typeof terminalCloseBindings>>([])
  useEffect(() => setBindings(terminalCloseBindings(desktopShortcutProfile())), [])
  // A partially typed confirmation belongs only to the original pane selection.
  const keys = useMemo(() => terminalCloseMatcher(bindings), [bindings, targets])
  const locale = useContext(DesktopLanguage)
  const name = title?.trim()
  return (
    <AlertDialog.Root
      open={count > 0}
      onOpenChange={(open, details) => {
        // The popup resolves Escape through the profile. A native cancel
        // must not bypass an unbound key or a pending chord.
        if (details.reason === 'escape-key') return details.cancel()
        if (!open) cancel()
      }}
    >
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop onClick={cancel} />
        <AlertDialog.Popup
          className={styles.card}
          onBlur={keys.reset}
          onKeyDown={(event) => {
            const action = keys.match(
              event,
              event.nativeEvent.isComposing,
              !!(event.target as HTMLElement).closest('[data-terminal-cancel]'),
            )
            if (!action) return
            event.preventDefault()
            event.stopPropagation()
            if (action === 'confirm') confirm()
            if (action === 'dismiss') cancel()
          }}
        >
          <div className={styles.header}>
            <AlertDialog.Title className={styles.title}>
              {count > 1
                ? desktopText(locale, 'terminal.close_group_title', { count })
                : name
                  ? desktopText(locale, 'terminal.close_title_named', { name })
                  : desktopText(locale, 'terminal.close_title')}
            </AlertDialog.Title>
            <AlertDialog.Description className={styles.description}>
              {desktopText(
                locale,
                count > 1
                  ? 'terminal.close_group_description'
                  : running
                    ? 'terminal.close_description'
                    : 'terminal.close_unknown_description',
              )}
            </AlertDialog.Description>
          </div>
          <div className={styles.actions}>
            <Action type="button" autoFocus onClick={confirm}>
              <svg
                width="15"
                height="15"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                strokeLinejoin="round"
                aria-hidden="true"
              >
                <path d="M3 6h18M8 6V4h8v2m3 0-1 14H6L5 6m4 4v6m6-6v6" />
              </svg>
              {desktopText(locale, 'terminal.kill')}
            </Action>
            <AlertDialog.Close data-terminal-cancel="" className={styles.action()}>
              <svg
                width="15"
                height="15"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                aria-hidden="true"
              >
                <path d="M6 6l12 12M6 18 18 6" />
              </svg>
              {desktopText(locale, 'common.cancel')}
            </AlertDialog.Close>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}

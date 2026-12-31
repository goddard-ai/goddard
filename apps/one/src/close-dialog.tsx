import { useContext, useEffect, useMemo, useState } from 'react'
import { desktopShortcutProfile } from './desktop-shortcuts.macos'
import { closeBindings, closeMatcher } from './close-shortcuts'
import { DesktopLanguage, desktopText } from './desktop-language'
import { AlertDialog } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import styles from './close-dialog.style'

const Action = createButton(styles.action)

export function CloseDialog({
  kind,
  request,
  title,
  lines,
  label,
  icon,
  confirm,
  cancel,
  focusCancel = false,
}: {
  kind: 'app' | 'terminal'
  request: object | null
  title: string
  lines: string[]
  label: string
  icon: 'power' | 'hide' | 'trash'
  focusCancel?: boolean
  confirm: () => void
  cancel: () => void
}) {
  const [bindings, setBindings] = useState<ReturnType<typeof closeBindings>>([])
  useEffect(() => setBindings(closeBindings(kind, desktopShortcutProfile())), [kind])
  // A partially typed confirmation belongs only to the original close request.
  const keys = useMemo(() => closeMatcher(bindings), [bindings, request])
  const locale = useContext(DesktopLanguage)
  return (
    <AlertDialog.Root
      open={!!request}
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
              !!(event.target as HTMLElement).closest('[data-close-cancel]'),
            )
            if (!action) return
            event.preventDefault()
            event.stopPropagation()
            if (action === 'confirm') confirm()
            if (action === 'dismiss') cancel()
          }}
        >
          <div className={styles.header}>
            <AlertDialog.Title className={styles.title}>{title}</AlertDialog.Title>
            <AlertDialog.Description className={styles.description}>
              {lines.map((line, i) => (
                <span key={i}>{line}</span>
              ))}
            </AlertDialog.Description>
          </div>
          <div className={styles.actions}>
            <Action type="button" autoFocus={!focusCancel} onClick={confirm}>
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
                {icon === 'power' ? (
                  <path d="M12 2v10M6.34 5.34a9 9 0 1 0 11.32 0" />
                ) : icon === 'hide' ? (
                  <path d="m2 2 20 20M9.88 9.88a3 3 0 0 0 4.24 4.24M6.61 6.61A16 16 0 0 0 2 12s3.5 7 10 7a10 10 0 0 0 5.39-1.61M10.73 5.07A10 10 0 0 1 12 5c6.5 0 10 7 10 7a17 17 0 0 1-2.16 3.19" />
                ) : (
                  <path d="M3 6h18M8 6V4h8v2m3 0-1 14H6L5 6m4 4v6m6-6v6" />
                )}{' '}
              </svg>
              {label}
            </Action>
            <AlertDialog.Close autoFocus={focusCancel} data-close-cancel="" className={styles.action()}>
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

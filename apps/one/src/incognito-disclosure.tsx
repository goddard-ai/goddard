import { useContext } from 'react'
import { DesktopLanguage, desktopText } from './desktop-language'
import { AlertDialog } from 'one/ui'
import { readMacDesktopState } from './legacy-terminal-state.macos'
import styles from './incognito-disclosure.style'

const key = 'goddard.one.incognito-disclosure.v1'

export function incognitoDisclosureAcknowledged() {
  try {
    if (localStorage.getItem(key) === '1') return true
    const state = readMacDesktopState()
    return (
      !!state &&
      typeof state === 'object' &&
      'incognito_disclosure_acknowledged' in state &&
      state.incognito_disclosure_acknowledged === true
    )
  } catch {
    return false
  }
}

export function acknowledgeIncognitoDisclosure() {
  try {
    localStorage.setItem(key, '1')
  } catch {
    /* Show the disclosure again next time. */
  }
}

export function IncognitoDisclosure({ confirm, cancel }: { confirm(): void; cancel(): void }) {
  const locale = useContext(DesktopLanguage)
  return (
    <AlertDialog.Root
      open
      onOpenChange={(open) => {
        if (!open) cancel()
      }}
    >
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop className={styles.scrim} />
        <AlertDialog.Popup className={styles.card}>
          <div className={styles.body}>
            <AlertDialog.Title className={styles.title}>
              {desktopText(locale, 'session.incognito_disclosure_title')}
            </AlertDialog.Title>
            <AlertDialog.Description className={styles.description}>
              {desktopText(locale, 'session.incognito_disclosure_description')}
            </AlertDialog.Description>
            <p className={styles.description}>
              {desktopText(locale, 'session.incognito_disclosure_memory')}
            </p>
          </div>
          <div className={styles.actions}>
            <button type="button" autoFocus className={styles.action} onClick={confirm}>
              <svg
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
                <path d="m2 2 20 20" />
                <path d="M6.71 6.71C4.83 7.85 3.34 9.67 2.5 12c1.73 4.39 5.42 7 9.5 7 1.66 0 3.24-.43 4.62-1.21" />
                <path d="M10.73 5.08A9.72 9.72 0 0 1 12 5c4.08 0 7.77 2.61 9.5 7a11.2 11.2 0 0 1-1.8 3.06" />
                <path d="M14.12 14.12a3 3 0 1 1-4.24-4.24" />
              </svg>
              {desktopText(locale, 'session.incognito_disclosure_continue')}
            </button>
            <AlertDialog.Close className={styles.action}>
              <svg
                width="14"
                height="14"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                aria-hidden="true"
              >
                <path d="m18 6-12 12M6 6l12 12" />
              </svg>
              {desktopText(locale, 'common.cancel')}
            </AlertDialog.Close>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}

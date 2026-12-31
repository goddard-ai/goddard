import { Tooltip } from 'one/ui'
import { useSnapshot } from 'onyxia/valtio'
import { useContext } from 'react'
import type { ComposerDictation } from './composer-dictation'
import { DesktopLanguage, desktopText } from './desktop-language'
import styles from './dictation-chip.style'
import chip from './goal-chip.style'

export function MicrophoneIcon({ size = 14, recording = false }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {recording ? (
        <rect x="3" y="3" width="18" height="18" rx="2" />
      ) : (
        <>
          <rect x="9" y="2" width="6" height="12" rx="3" />
          <path d="M5 10v1a7 7 0 0 0 14 0v-1M12 18v4" />
        </>
      )}
    </svg>
  )
}

export function DictationChip({ dictation }: { dictation: ComposerDictation }) {
  const locale = useContext(DesktopLanguage)
  const { phase, error } = useSnapshot(dictation.state)
  const recording = phase === 'recording'
  const pending = phase === 'preparing' || phase === 'transcribing'
  const status = recording
    ? desktopText(locale, 'composer.dictation_recording')
    : phase === 'preparing'
      ? desktopText(locale, 'composer.dictation_downloading')
      : phase === 'transcribing'
        ? desktopText(locale, 'composer.dictation_transcribing')
        : phase === 'error'
          ? error
          : ''
  const label = recording
    ? desktopText(locale, 'composer.dictation_stop')
    : status || desktopText(locale, 'composer.dictation_start')
  return (
    <>
      <Tooltip.Root>
        <Tooltip.Trigger
          className={styles.button}
          data-recording={recording}
          aria-label={label}
          disabled={pending}
          onClick={() => void dictation.toggle()}
        >
          <MicrophoneIcon recording={recording} />
        </Tooltip.Trigger>
        <Tooltip.Popup className={chip.tooltip} side="top" sideOffset={6}>
          {label}
        </Tooltip.Popup>
      </Tooltip.Root>
      {status && (
        <span role="status" data-recording={recording} className={styles.status}>
          {status}
        </span>
      )}
    </>
  )
}

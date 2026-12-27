import styles from './incognito-chip.style'

export function IncognitoChip({ disable, disabled }: { disable?: () => void; disabled: boolean }) {
  return (
    <div className={styles.chip}>
      <TemporaryChatIcon />
      Temporary
      {disable && (
        <button
          type="button"
          className={styles.close}
          aria-label="Disable temporary chat"
          disabled={disabled}
          onClick={disable}
        >
          <svg
            width="9"
            height="9"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            aria-hidden="true"
          >
            <path d="m18 6-12 12M6 6l12 12" />
          </svg>
        </button>
      )}
    </div>
  )
}

export function TemporaryChatIcon() {
  return (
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
      <path d="M15 10v1" />
      <path d="M7.528 20.472a1.6 1.6 0 0 1 2.277 0l1.057 1.056a1.6 1.6 0 0 0 2.276 0l1.057-1.056a1.6 1.6 0 0 1 2.277 0l1.114 1.114a1.4 1.4 0 0 0 2.414-1V10a8 8 0 0 0-16 0v10.586a1.4 1.4 0 0 0 2.414 1z" />
      <path d="M9 10v1" />
    </svg>
  )
}

import styles from './history-buttons.style'

export function HistoryButtons({
  back,
  forward,
  move,
}: {
  back: boolean
  forward: boolean
  move(direction: -1 | 1): void
}) {
  return (
    <>
      <button
        type="button"
        className={styles.historyButton}
        aria-label="Back"
        disabled={!back}
        onClick={() => move(-1)}
      >
        <svg width="14" height="14" viewBox="0 0 56 56" fill="currentColor" aria-hidden="true">
          <path d="M6.238 28c0 .586.258 1.125.727 1.57l15.562 15.54c.492.445.985.656 1.524.656c1.172 0 2.062-.844 2.062-2.016c0-.562-.21-1.125-.586-1.477l-5.226-5.343l-7.922-7.196l5.695.352H47.7c1.219 0 2.063-.867 2.063-2.086s-.844-2.086-2.063-2.086H18.074l-5.672.352l7.899-7.196l5.226-5.343c.399-.376.586-.915.586-1.477c0-1.172-.89-2.016-2.062-2.016c-.54 0-1.055.188-1.57.704L6.964 26.43c-.469.445-.727.984-.727 1.57" />
        </svg>
      </button>
      <button
        type="button"
        className={styles.historyButton}
        aria-label="Forward"
        disabled={!forward}
        onClick={() => move(1)}
      >
        <svg width="14" height="14" viewBox="0 0 56 56" fill="currentColor" aria-hidden="true">
          <path d="M49.762 28c0-.586-.234-1.125-.703-1.57L33.543 10.938c-.516-.516-1.031-.704-1.594-.704c-1.148 0-2.039.844-2.039 2.016c0 .563.188 1.101.563 1.477l5.25 5.343l7.898 7.196l-5.672-.352H8.301c-1.195 0-2.063.867-2.063 2.086s.867 2.086 2.063 2.086h29.648l5.696-.352l-7.922 7.196l-5.25 5.343c-.375.352-.563.914-.563 1.477c0 1.172.89 2.016 2.04 2.016c.562 0 1.054-.211 1.523-.657L49.059 29.57c.469-.445.703-.984.703-1.57" />
        </svg>
      </button>
    </>
  )
}

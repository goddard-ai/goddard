import { createButton } from 'onyxia/pandacss'
import { useSnapshot } from 'onyxia/valtio'
import type { railViewport } from './transcript-rail'
import { showTranscriptBottom } from './transcript-position'
import styles from './transcript-bottom.style'

const BottomButton = createButton(() => styles.button)

export function TranscriptBottom({
  viewport,
  historical,
  onReturn,
}: {
  viewport: ReturnType<typeof railViewport>
  historical: boolean
  onReturn: () => void
}) {
  const state = useSnapshot(viewport)
  if (!showTranscriptBottom(state, historical)) return null
  return (
    <BottomButton
      type="button"
      aria-label="Scroll to bottom"
      onClick={(event) => {
        event.stopPropagation()
        onReturn()
      }}
    >
      <svg
        aria-hidden="true"
        width="16"
        height="16"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
      >
        <path d="M12 5v14M5 12l7 7 7-7" />
      </svg>
    </BottomButton>
  )
}

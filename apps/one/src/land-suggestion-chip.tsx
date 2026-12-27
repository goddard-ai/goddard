import { Tooltip } from 'one/ui'
import type { WakuClient } from '@waku/client'
import { createButton } from 'onyxia/pandacss'
import { useLayoutEffect, useState } from 'react'
import { watchLandSuggestion, type LandCandidate } from './land-suggestion'
import styles from './land-suggestion-chip.style'

export function useLandSuggestion(
  client: WakuClient | null,
  checkout: string | undefined,
  candidate: LandCandidate | null,
) {
  const [offer, setOffer] = useState<{
    client: WakuClient
    key: string
    current: () => boolean
  } | null>(null)
  const key = candidate && checkout ? JSON.stringify([checkout, candidate]) : null
  useLayoutEffect(() => {
    setOffer(null)
    if (!key || !client || !checkout || !candidate) return
    return watchLandSuggestion(client, checkout, candidate, (current) => {
      setOffer(current ? { client, key, current } : null)
    })
  }, [client, key])
  return offer && offer.client === client && offer.key === key ? offer.current : null
}

const Chip = createButton(() => styles.chip)
export function LandSuggestionChip({ accept }: { accept: () => void }) {
  return (
    <div className={styles.row}>
      <Tooltip.Root>
        <Tooltip.Trigger render={<Chip type="button" onClick={accept} aria-label="Land" />}>
          <svg
            width="11"
            height="11"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <circle cx="18" cy="18" r="3" />
            <circle cx="6" cy="6" r="3" />
            <path d="M6 21V9a9 9 0 0 0 9 9" />
          </svg>
          Land
          <span className={styles.hint}>⌘↩</span>
        </Tooltip.Trigger>
        <Tooltip.Popup className={styles.tooltip} side="top" sideOffset={6}>
          Land
        </Tooltip.Popup>
      </Tooltip.Root>
    </div>
  )
}

import type { GitOffer, GitSuggestion } from './git-suggestions'
import type { LandingFollowUp } from './landing-follow-up'
import { Tooltip } from 'one/ui'
import type { WakuClient } from '@waku/client'
import { createButton } from 'onyxia/pandacss'
import { createContext, useLayoutEffect, useState } from 'react'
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

export const GitSuggestionAction = createContext<((offer: GitOffer) => boolean) | null>(null)

export const LandingFollowUpAction = createContext<
  ((client: WakuClient, offer: LandingFollowUp) => void) | null
>(null)

const Chip = createButton(() => styles.chip)
export function LandSuggestionChip({
  children,
  accept,
  label,
  prompt,
  git,
}: {
  children?: React.ReactNode
  accept: () => void
  label: string
  prompt?: string
  git?: GitSuggestion
}) {
  return (
    <div className={styles.row}>
      {children}
      <Tooltip.Root>
        <Tooltip.Trigger render={<Chip type="button" onClick={accept} aria-label={label} />}>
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
            {git === 'commit' ? (
              <>
                <path d="M3 12h5m8 0h5" />
                <circle cx="12" cy="12" r="4" />
              </>
            ) : git === 'sync' ? (
              <path d="M12 5v14m-7-7 7 7 7-7" />
            ) : prompt ? (
              <path d="M21 11.5a8.5 8.5 0 0 1-12.3 7.6L3 21l1.9-5.7A8.5 8.5 0 1 1 21 11.5Z" />
            ) : git === 'push' || label === 'Push changes' ? (
              <path d="M12 19V5M5 12l7-7 7 7" />
            ) : label === 'Archive' ? (
              <>
                <rect x="2" y="3" width="20" height="5" rx="1" />
                <path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8M10 12h4" />
              </>
            ) : (
              <>
                <circle cx="18" cy="18" r="3" />
                <circle cx="6" cy="6" r="3" />
                <path d="M6 21V9a9 9 0 0 0 9 9" />
              </>
            )}
          </svg>
          {label}
          <span className={styles.hint}>⌘↩</span>
        </Tooltip.Trigger>
        <Tooltip.Popup className={styles.tooltip} side="top" sideOffset={6}>
          {prompt ?? label}
        </Tooltip.Popup>
      </Tooltip.Root>
    </div>
  )
}

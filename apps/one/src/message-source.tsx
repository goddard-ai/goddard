import type { BossIdentity } from '@waku/client'
import { senderAvatar } from './sender-avatar'
import { mascotSource } from './mascot-pack.macos'
import { useContext, useEffect, useState } from 'react'
import { createButton } from 'onyxia/pandacss'
import { useSnapshot } from 'onyxia/valtio'
import { DesktopLanguage, desktopText } from './desktop-language'
import { autoPromptForContent, type createMessageSources } from './message-sources'
import styles from './message-source.style'

const AgentLink = createButton(() => styles.link)
const Disable = createButton(() => styles.disable)

export function MessageSource({
  sources,
  sender,
  content,
  visit,
}: {
  sources: ReturnType<typeof createMessageSources>
  sender?: string | null
  content: string
  visit?: (url: string) => void
}) {
  const locale = useContext(DesktopLanguage)
  const hasSender = !!sender
  useEffect(() => sources.observe(hasSender), [sources, hasSender])
  const snapshot = useSnapshot(sources.state)
  const identity = sender ? snapshot.identities.get(sender) : undefined
  const rule = autoPromptForContent(content, snapshot.rules)
  const label =
    sender && !identity ? (
      <>
        <svg
          width="10"
          height="10"
          aria-hidden="true"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth={2}
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <path d="M12 8V4H8M2 14h2m16 0h2M9 13v2m6-2v2" />
          <rect x="4" y="8" width="16" height="12" rx="2" />
        </svg>
        {desktopText(locale, 'transcript.sent_by_agent')}
      </>
    ) : null
  return (
    <>
      {identity ? (
        <div className={styles.named}>
          <SenderAvatar
            key={identity.avatarStyle + ':' + identity.avatarSeed}
            identity={identity}
          />
          {desktopText(locale, 'transcript.sent_by_boss', { name: identity.name })}
        </div>
      ) : sender && visit ? (
        <AgentLink
          type="button"
          onClick={(event) => {
            event.stopPropagation()
            visit('goddard://task/' + sender)
          }}
        >
          {label}
        </AgentLink>
      ) : sender ? (
        <div className={styles.chip}>{label}</div>
      ) : null}
      {rule && (
        <div className={styles.automatic}>
          <span>{desktopText(locale, 'auto_prompts.sent_by', { name: rule.name })}</span>
          <Disable
            type="button"
            disabled={!!snapshot.saving}
            onClick={(event) => {
              event.stopPropagation()
              void sources.disable(rule.id, content)
            }}
          >
            {desktopText(
              locale,
              snapshot.failed === rule.id ? 'common.retry' : 'auto_prompts.disable',
            )}
          </Disable>
        </div>
      )}
    </>
  )
}

export function SenderAvatar({
  identity,
  sidebar,
  intro,
}: {
  identity: BossIdentity
  sidebar?: boolean
  intro?: boolean
}) {
  const { avatarSeed, avatarStyle } = identity
  const [source, setSource] = useState<string | null>(null)
  useEffect(() => {
    let current = true
    async function load() {
      try {
        const url =
          avatarStyle === 'mascots'
            ? await mascotSource(avatarSeed)
            : 'data:image/svg+xml;base64,' + btoa(senderAvatar(avatarStyle, avatarSeed))
        if (current) setSource(url)
      } catch {
        // Match the desktop's initial fallback when a pack or style is unavailable.
      }
    }
    void load()
    return () => {
      current = false
    }
  }, [avatarSeed, avatarStyle])
  const circle = avatarStyle === 'lineFace'
  return source ? (
    <img
      className={styles.avatar}
      data-sidebar={sidebar}
      data-intro={intro}
      data-circle={circle}
      src={source}
      alt=""
      onError={() => setSource(null)}
    />
  ) : (
    <span
      className={styles.initial}
      data-sidebar={sidebar}
      data-intro={intro}
      data-circle={circle}
      aria-hidden="true"
    >
      {Array.from(identity.name)[0] ?? 'B'}
    </span>
  )
}

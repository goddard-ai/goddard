import { useContext, useLayoutEffect, useRef, useState } from 'react'
import { createButton } from 'onyxia/pandacss'
import type { WakuClient } from '@waku/client'
import { desktopText, DesktopLanguage } from './desktop-language'
import { retryBossRotation, type ManagedMember } from './managed-identity'
import { AccessIcon } from './workspace-keyboard-picker'
import styles from './boss-lifecycle.style'

const Retry = createButton(() => styles.retry)

export function BossLifecycle({
  member,
  client,
  current,
  refresh,
}: {
  member: ManagedMember
  client: WakuClient
  current: () => boolean
  refresh: () => void
}) {
  const locale = useContext(DesktopLanguage)
  const mounted = useRef(false)
  const sending = useRef(false)
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string>()
  useLayoutEffect(() => {
    mounted.current = true
    return () => {
      mounted.current = false
    }
  }, [])
  const status = member.rotation
  if (!status) return null
  const paused = status.phase === 'paused'
  const active = () => mounted.current && current()
  async function retry() {
    if (!active() || sending.current) return
    sending.current = true
    setPending(true)
    setError(undefined)
    try {
      const result = await retryBossRotation(client, member, active)
      if (active() && result === 'unexpected')
        setError(desktopText(locale, 'boss.unexpected_response'))
    } catch (cause) {
      if (active())
        setError(
          desktopText(locale, 'boss.failed', {
            error: cause instanceof Error ? cause.message : String(cause),
          }),
        )
    } finally {
      sending.current = false
      if (mounted.current) setPending(false)
      refresh()
    }
  }
  return (
    <section className={styles.card} aria-live="polite">
      <div className={styles.header} data-paused={paused}>
        <AccessIcon icon={paused ? 'alert' : 'hourglass'} size={13} />
        <span className={styles.title}>
          {desktopText(
            locale,
            paused ? 'boss.rotation_paused_title' : 'boss.rotation_delayed_title',
          )}
        </span>
        <span className={styles.detail}>
          {desktopText(
            locale,
            paused ? 'boss.rotation_paused_detail' : 'boss.rotation_delayed_detail',
          )}
        </span>
      </div>
      {paused && status.cause && <span className={styles.cause}>{status.cause}</span>}
      {paused && (
        <Retry type="button" disabled={pending} onClick={() => void retry()}>
          {desktopText(locale, 'boss.rotation_retry')}
        </Retry>
      )}
      {error && (
        <span role="alert" className={styles.cause}>
          {error}
        </span>
      )}
    </section>
  )
}

import type { WakuClient } from '@waku/client'
import { One } from 'one'
import { Markdown } from 'one/markdown'
import { useEffect, useState } from 'react'
import { DesktopSidePanel } from './desktop-side-panel'
import { SurfaceStrip } from './surface-chooser'
import { watchPlanDocument, type PlanDocument } from './plan-document'
import styles from './plan-panel.style'

export function usePlanDocument(
  client: WakuClient | null,
  session: string | null,
  path: string | null,
  refresh: number,
) {
  const [loaded, setLoaded] = useState<{
    client: WakuClient
    session: string
    path: string
    refresh: number
    document: PlanDocument
  } | null>(null)
  useEffect(() => {
    if (!client || !session || !path) {
      setLoaded(null)
      return
    }
    return watchPlanDocument(client, session, (document) => {
      setLoaded((previous) => {
        if (
          previous?.client === client &&
          previous.session === session &&
          previous.path === path &&
          previous.refresh === refresh
        ) {
          const old = previous.document
          if ('error' in document && 'error' in old && old.error === document.error) return previous
          if (
            'reviewed' in document &&
            'reviewed' in old &&
            old.reviewed.ownerId === document.reviewed.ownerId &&
            old.reviewed.planId === document.reviewed.planId &&
            old.reviewed.contentDigest === document.reviewed.contentDigest
          )
            return previous
        }
        return { client, session, path, refresh, document }
      })
    })
  }, [client, session, path, refresh])
  return loaded &&
    loaded.client === client &&
    loaded.session === session &&
    loaded.path === path &&
    loaded.refresh === refresh
    ? loaded.document
    : null
}

export function PlanPanel({
  document,
  displayed,
}: {
  document: PlanDocument | null
  displayed: { current: PlanDocument | null }
}) {
  useEffect(() => {
    displayed.current = document
  }, [document, displayed])
  const [linkError, setLinkError] = useState(false)
  return (
    <DesktopSidePanel surface="plan" tabIndex={-1} aria-label="Plan" className={styles.panel}>
      <SurfaceStrip />
      {!document ? (
        <div role="status" className={styles.status}>
          Loading…
        </div>
      ) : 'error' in document ? (
        <div role="status" className={styles.status}>
          <strong>The design doc could not be loaded.</strong>
          <span>{document.error}</span>
        </div>
      ) : (
        <div tabIndex={0} aria-label="Plan document" className={styles.body}>
          {linkError && <div role="status">Could not open the link.</div>}
          <Markdown
            source={document.content}
            onLinkPress={(url) => {
              if (!/^(?:https?:\/\/|mailto:)/i.test(url)) return setLinkError(true)
              setLinkError(false)
              void One.Linking.open(url).catch(() => setLinkError(true))
            }}
          />
        </div>
      )}
    </DesktopSidePanel>
  )
}

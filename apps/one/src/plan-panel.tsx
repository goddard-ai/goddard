import type { WakuClient } from '@waku/client'
import { One } from 'one'
import { Markdown } from 'one/markdown'
import { useEffect, useState, useMemo, useRef } from 'react'
import { DesktopSidePanel } from './desktop-side-panel'
import { AnnotationOffer, annotationSelection } from './annotation-offer'
import { existingPlanPassage, pressedPlanPassage } from './plan-annotation-edit'
import type { createComposerDraftStore } from './composer-draft-store'
import { planPassage, markdownSelection } from './plan-annotation'
import type { AnnotationPassage } from './transcript-annotation'
import { SurfaceStrip } from './surface-chooser'
import {
  watchPlanDocument,
  watchLinkedDocument,
  type LinkedDocument,
  type PlanDocument,
} from './plan-document'
import styles from './plan-panel.style'
import { usePlanWireframe, type PlanSource } from './plan-wireframe-view'
import { planLink, planLanding, type PlanLocation } from './plan-links'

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

type PlanAnnotations = {
  session: string
  store: ReturnType<typeof createComposerDraftStore>
  commit: (passage: AnnotationPassage, comment: string | null) => Promise<void>
  focus: () => void
}

type Navigation = {
  path: string
  location?: PlanLocation
  openFile: (path: string, location?: PlanLocation) => void
  openTask: (target: { taskId?: string; messageId?: string }) => Promise<unknown>
}

export function PlanPanel({
  document,
  displayed,
  source,
  ...navigation
}: Navigation & {
  source: PlanSource
  document: PlanDocument | null
  annotations?: PlanAnnotations
  displayed: { current: PlanDocument | null }
}) {
  const companion = usePlanWireframe(source, navigation.path)
  const showingDocument = !companion?.body
  useEffect(() => {
    // A plan revised behind a wireframe has not been shown for approval.
    if (showingDocument) displayed.current = document
  }, [document, displayed, showingDocument])
  return <PlanReader {...navigation} document={document} companion={companion} pinned />
}

export function LinkedPlanPanel({ client, ...navigation }: Navigation & { client: WakuClient }) {
  const [loaded, setLoaded] = useState<{
    client: WakuClient
    path: string
    document: LinkedDocument
  } | null>(null)
  const { path } = navigation
  useEffect(
    () => watchLinkedDocument(client, path, (document) => setLoaded({ client, path, document })),
    [client, path],
  )
  const document = loaded?.client === client && loaded.path === path ? loaded.document : null
  return <PlanReader {...navigation} document={document} />
}

function PlanReader({
  path,
  location,
  openFile,
  openTask,
  document,
  pinned,
  companion,
  annotations,
}: Navigation & {
  document: LinkedDocument | null
  pinned?: boolean
  companion?: ReturnType<typeof usePlanWireframe>
  annotations?: PlanAnnotations
}) {
  const body = useRef<HTMLDivElement | null>(null)
  const press = useRef<{ x: number; y: number } | null>(null)
  const [annotationError, setAnnotationError] = useState<string | null>(null)
  const [linkError, setLinkError] = useState(false)
  const text = document && 'content' in document ? document.content : null
  const landing = useMemo(() => (text ? planLanding(text, location) : null), [text, location])
  const anchor = useRef<HTMLDivElement | null>(null)
  const hasLanding = !!landing
  useEffect(() => {
    if (hasLanding) anchor.current?.scrollIntoView({ block: 'start' })
  }, [location, hasLanding])
  function save(passage: AnnotationPassage, comment: string | null) {
    setAnnotationError(null)
    void annotations?.commit(passage, comment).catch((error) => {
      setAnnotationError(error instanceof Error ? error.message : 'Could not update annotation.')
    })
  }
  function openLink(url: string) {
    const link = planLink(path, url)
    setLinkError(!link)
    if (!link) return
    if (link.kind === 'file') return openFile(link.path, link.location)
    const opening = link.kind === 'task' ? openTask(link.task) : One.Linking.open(link.url)
    void opening.catch(() => setLinkError(true))
  }
  return (
    <DesktopSidePanel
      surface="plan"
      tabIndex={-1}
      aria-label={pinned ? 'Plan' : path}
      className={styles.panel}
    >
      <SurfaceStrip />
      {companion?.header}
      {companion?.body ??
        (!document ? (
          <div role="status" className={styles.status}>
            Loading…
          </div>
        ) : 'error' in document ? (
          <div role="status" className={styles.status}>
            <strong>
              {pinned ? 'The design doc could not be loaded.' : 'The file could not be loaded.'}
            </strong>
            <span>{document.error}</span>
          </div>
        ) : (
          <div
            ref={body}
            onPointerDown={(event) => {
              press.current = event.button === 0 ? { x: event.clientX, y: event.clientY } : null
            }}
            tabIndex={0}
            aria-label={pinned ? 'Plan document' : path}
            className={styles.body}
          >
            {annotationError && <div role="alert">{annotationError}</div>}
            {linkError && <div role="status">Could not open the link.</div>}
            {landing?.before && (
              <Markdown userSelect="text" source={landing.before} onLinkPress={openLink} />
            )}
            {landing ? (
              <div ref={anchor}>
                <Markdown userSelect="text" source={landing.after} onLinkPress={openLink} />
              </div>
            ) : (
              <Markdown userSelect="text" source={document.content} onLinkPress={openLink} />
            )}
          </div>
        ))}
      {!companion?.body && annotations && text && (
        <AnnotationOffer
          owner={body}
          focus={annotations.focus}
          read={(event) => {
            const root = body.current
            if (
              !root ||
              !root.contains(
                event.type === 'keydown'
                  ? globalThis.document.activeElement
                  : (event.target as Node),
              )
            )
              return null
            const start = press.current
            press.current = null
            const selection = annotationSelection()
            const selected = markdownSelection(selection, root)
            if (!selected) {
              const pointer = event as PointerEvent
              if (
                event.type !== 'pointerup' ||
                pointer.button !== 0 ||
                !event.target ||
                !start ||
                Math.abs(start.x - pointer.clientX) > 4 ||
                Math.abs(start.y - pointer.clientY) > 4
              )
                return null
              return pressedPlanPassage(
                annotations.store,
                annotations.session,
                path,
                text,
                selection,
                event.target as Element,
                pointer.altKey,
              )
            }
            const passage = planPassage(
              annotations.session,
              path,
              text,
              selected.text,
              selected.context,
            )
            if (!passage) {
              if (event.type === 'keydown')
                setAnnotationError('Select a longer passage to locate it in the plan.')
              return null
            }
            setAnnotationError(null)
            if (event.type === 'pointerup' && !root.contains(globalThis.document.activeElement))
              root.focus()
            return existingPlanPassage(annotations.store, passage)
          }}
          commit={save}
          remove={(passage) => save(passage, null)}
        />
      )}
    </DesktopSidePanel>
  )
}

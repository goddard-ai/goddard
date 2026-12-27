import type { WakuClient } from '@waku/client'
import { memo, useEffect, useMemo, useRef, useState } from 'react'
import { HtmlWireframeView } from './html-wireframe-view.macos'
import { GitActionIcon } from './git-action-icon'
import { revisedScreen, watchDesktopWireframes, type PlanPreview } from './plan-wireframe'
import type { FeedbackTarget } from './wireframe-comments'
import type { WireNode, WireScreen } from './wireframe'
import { fitScreen, scrollWireframe, wireNodeStyle } from './wireframe-layout'
import styles from './plan-wireframe-view.style'

export type PlanSource = {
  desktop: WakuClient | null
  owner: WakuClient | null
  session: string | null
  feedback?: FeedbackTarget
  request?: () => boolean
}

export function usePlanWireframe(source: PlanSource, path: string) {
  const { desktop, owner, session, request } = source
  const documentId = useRef<string | null>(null)
  const viewState = useMemo<{ current: Record<string, unknown> | null }>(
    () => ({ current: null }),
    [desktop, owner, session, path],
  )
  const [state, setState] = useState<{
    desktop: WakuClient
    owner: WakuClient
    path: string
    session: string
    preview: PlanPreview
    selected: boolean
    index: number
  } | null>(null)
  useEffect(() => {
    setState(null)
    if (!desktop || !owner || !session) return
    return watchDesktopWireframes(desktop, owner, path, (preview) => {
      const id =
        preview && 'type' in preview && preview.type === 'html' ? preview.document.id : null
      if (id !== documentId.current) viewState.current = null
      documentId.current = id
      const requested = !!preview && !!request?.()
      setState((previous) => {
        if (!preview) return null
        // Task broadcasts also arrive when the companion has not changed.
        const last = previous?.preview
        if (
          'type' in preview &&
          preview.type === 'html' &&
          last &&
          'type' in last &&
          last.type === 'html' &&
          last.document.revision === preview.document.revision
        )
          return previous
        return {
          desktop,
          owner,
          path,
          session,
          preview,
          selected: requested || !!previous?.selected,
          index: revisedScreen(last ?? null, previous?.index ?? 0, preview),
        }
      })
    })
  }, [desktop, owner, path, session, viewState, request])
  if (
    !state ||
    state.path !== path ||
    state.session !== session ||
    state.owner !== owner ||
    state.desktop !== desktop
  )
    return null
  return {
    header: (
      <div className={styles.header}>
        {['Document', 'Wireframe'].map((label, i) => {
          const selected = i === 1
          const active = state.selected === selected
          return (
            <button
              key={label}
              type="button"
              aria-pressed={active}
              className={styles.tab}
              onClick={() => setState((current) => current && { ...current, selected })}
            >
              {label}
              {active && <GitActionIcon name="check" size={12} />}
            </button>
          )
        })}
        {state.preview && 'type' in state.preview && state.preview.type === 'html' && (
          <span className={styles.path}>{state.preview.path}</span>
        )}
      </div>
    ),
    body: state.selected ? (
      <Preview
        source={source}
        viewState={viewState}
        preview={state.preview}
        index={state.index}
        choose={(index) => setState((current) => current && { ...current, index })}
      />
    ) : null,
  }
}

function Preview({
  source,
  viewState,
  preview,
  index,
  choose,
}: {
  source: PlanSource
  viewState: { current: Record<string, unknown> | null }
  preview: PlanPreview
  index: number
  choose: (index: number) => void
}) {
  const viewport = useRef<HTMLDivElement>(null)
  if (!preview) return null
  if ('error' in preview)
    return (
      <div role="alert" className={styles.error}>
        {preview.error}
      </div>
    )
  if (preview.type === 'html' && source.owner && source.session)
    return (
      <HtmlWireframeView
        key={preview.document.revision}
        model={preview.document}
        viewState={viewState}
        client={source.owner}
        session={source.session}
        path={preview.path}
        feedback={source.feedback}
        index={index}
        choose={choose}
      />
    )
  if (preview.type !== 'json') return null
  const screens = preview.document.screens
  const screen = screens[index]
  if (!screen)
    return (
      <div role="status" className={styles.status}>
        This wireframe has no screens
      </div>
    )
  function step(delta: number) {
    choose(Math.max(0, Math.min(screens.length - 1, index + delta)))
    if (viewport.current) scrollWireframe(viewport.current, 'Home')
  }
  return (
    <>
      <div className={styles.picker}>
        <button type="button" className={styles.step} onClick={() => step(-1)}>
          Previous screen
        </button>
        <button type="button" className={styles.step} onClick={() => step(1)}>
          Next screen
        </button>
        <span role="status">
          {screen.name} · {index + 1}/{screens.length}
        </span>
      </div>
      <div
        className={styles.viewport}
        ref={viewport}
        tabIndex={0}
        aria-label={screen.name}
        onKeyDown={(event) => {
          if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return
          if (scrollWireframe(event.currentTarget, event.key)) {
            event.preventDefault()
            event.stopPropagation()
          }
        }}
      >
        <FittedScreen screen={screen} />
      </div>
    </>
  )
}

export const FittedScreen = memo(function FittedScreen({
  screen,
  centered,
}: {
  screen: WireScreen
  centered?: boolean
}) {
  const host = useRef<HTMLDivElement>(null)
  const [available, setAvailable] = useState(0)
  useEffect(() => {
    const element = host.current
    if (!element) return
    const measure = () => setAvailable(element.getBoundingClientRect().width)
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(element)
    return () => observer.disconnect()
  }, [])
  const { scale, width, height } = fitScreen(screen, available)
  return (
    <div ref={host} className={styles.measure}>
      {scale > 0 && (
        <div
          className={styles.screen}
          style={{
            width,
            height,
            marginInline: centered ? 'auto' : undefined,
            borderRadius: 10 * scale,
            borderWidth: scale,
          }}
        >
          <WireElement node={screen.root} parent={null} scale={scale} />
        </div>
      )}
    </div>
  )
})

function WireElement({
  node,
  parent,
  scale,
}: {
  node: WireNode
  parent: 'row' | 'column' | null
  scale: number
}) {
  const props = {
    style: wireNodeStyle(node, parent, scale),
    title: node.annotations,
    'aria-description': node.annotations,
  }
  switch (node.type) {
    case 'divider':
      return <div {...props} />
    case 'text':
      return (
        <div {...props} className={styles.text}>
          {node.text}
        </div>
      )
    case 'rect':
      return (
        <div {...props} className={node.label == null ? undefined : styles.label}>
          {node.label != null && <span className={styles.text}>{node.label}</span>}
        </div>
      )
    case 'frame':
      return (
        <div {...props}>
          {node.children.map((child, i) => (
            <WireElement key={i} node={child} parent={node.direction} scale={scale} />
          ))}
        </div>
      )
  }
}

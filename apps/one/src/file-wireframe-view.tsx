import { createContext, useEffect, useRef, useState } from 'react'
import type { WakuClient } from '@waku/client'
import type { FeedbackTarget } from './wireframe-comments'
import { parseWireframe } from './wireframe'
import { parseHtmlWireframe } from './html-wireframe'
import { HtmlWireframeView } from './html-wireframe-view.macos'
import { FittedScreen } from './plan-wireframe-view'
import { revisedScreen, type PlanPreview } from './plan-wireframe'
import styles from './file-wireframe-view.style'

type Owner = { client: WakuClient; session: string; cwd: string; feedback: FeedbackTarget }
export const FileWireframes = createContext<Owner | null>(null)

export function FileWireframeView({
  owner,
  path,
  text,
}: {
  owner: Owner
  path: string
  text: string
}) {
  const [state, setState] = useState<{
    text: string
    preview: NonNullable<PlanPreview>
    index: number
  } | null>(null)
  const viewState = useRef<Record<string, unknown> | null>(null)
  const identity = useRef<string | null>(null)
  useEffect(() => {
    let active = true
    async function parse(): Promise<NonNullable<PlanPreview>> {
      if (path.toLowerCase().endsWith('.html'))
        return { type: 'html', path, document: await parseHtmlWireframe(text) }
      return { type: 'json', path, document: parseWireframe(text) }
    }
    void parse()
      .catch((error) => ({
        error: error instanceof Error ? error.message : 'Could not load wireframe.',
      }))
      .then((preview) => {
        if (!active) return
        const id = 'type' in preview && preview.type === 'html' ? preview.document.id : null
        if (identity.current !== id) viewState.current = null
        identity.current = id
        setState((previous) => ({
          text,
          preview,
          index: revisedScreen(previous?.preview ?? null, previous?.index ?? 0, preview),
        }))
      })
    return () => {
      active = false
    }
  }, [path, text])
  if (!state || state.text !== text)
    return (
      <div role="status" className={styles.status}>
        Loading…
      </div>
    )
  const { preview, index } = state
  if ('error' in preview)
    return (
      <div role="alert" className={styles.status}>
        {preview.error}
      </div>
    )
  if (preview.type === 'html')
    return (
      <HtmlWireframeView
        key={preview.document.revision}
        {...owner}
        path={path}
        model={preview.document}
        viewState={viewState}
        index={index}
        choose={(index) => setState((previous) => previous && { ...previous, index })}
      />
    )
  if (!preview.document.screens.length)
    return (
      <div role="status" className={styles.status}>
        This wireframe has no screens
      </div>
    )
  return (
    <div className={styles.screens} tabIndex={0} aria-label="Wireframe preview">
      {preview.document.screens.map((screen, i) => (
        <div key={i} className={styles.screen}>
          <span>{screen.name}</span>
          <FittedScreen screen={screen} centered />
        </div>
      ))}
    </div>
  )
}

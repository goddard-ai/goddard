import { bossListFiles, bossReadFile, type WakuClient } from '@waku/client'
import { watchBossDocument } from './plan-document'
import { parseHtmlWireframe, type HtmlWireframe } from './html-wireframe'
import { parseWireframe, type Wireframe } from './wireframe'

export type PlanCompanion =
  | { type: 'json'; path: string; document: Wireframe }
  | { type: 'html'; path: string; document: HtmlWireframe }

export async function readPlanCompanion(
  client: WakuClient,
  plan: string,
): Promise<PlanCompanion | null> {
  if (!plan.endsWith('.md')) return null
  const parent = plan.substring(0, plan.lastIndexOf('/'))
  const stem = plan.slice(0, -3) + '.wireframe'
  const html = stem + '.html'
  const json = stem + '.json'
  const files = async () =>
    new Set(
      (await bossListFiles(client, parent))
        .filter((file) => !file.directory)
        .map((file) => file.path),
    )
  const listing = await files()
  const path = listing.has(html) ? html : listing.has(json) ? json : null
  if (!path) return null

  let source: string
  try {
    source = await bossReadFile(client, path)
  } catch (error) {
    // A companion removed between listing and reading is optional.
    if (!(await files()).has(path)) return null
    throw error
  }
  return path === html
    ? { type: 'html', path, document: await parseHtmlWireframe(source) }
    : { type: 'json', path, document: parseWireframe(source) }
}

export type PlanPreview = PlanCompanion | { error: string } | null

// The local desktop owns the experiment, even when the plan lives on another daemon.
export function watchPlanCompanion(
  client: WakuClient,
  plan: string,
  enabled: boolean,
  publish: (preview: PlanPreview) => void,
) {
  if (!enabled || !plan.endsWith('.md')) {
    publish(null)
    return () => {}
  }
  return watchBossDocument(client, () => readPlanCompanion(client, plan), publish)
}

// Resolve the opt-in from the desktop's daemon. A broadcast supersedes an
// outstanding settings read, and disabling immediately retires the remote watch.
export function watchDesktopWireframes(
  desktop: WakuClient,
  owner: WakuClient,
  plan: string,
  publish: (preview: PlanPreview) => void,
) {
  let unsubscribe: (() => void) | undefined
  const stop = watchWireframeSetting(desktop, (enabled) => {
    if (enabled) unsubscribe = watchPlanCompanion(owner, plan, true, publish)
    else {
      unsubscribe?.()
      unsubscribe = undefined
      publish(null)
    }
  })
  return () => {
    stop()
    unsubscribe?.()
  }
}

export function watchWireframeSetting(desktop: WakuClient, publish: (enabled: boolean) => void) {
  let generation = 0
  let stopped = false
  let online = false
  let active = false
  function apply(enabled: boolean) {
    if (stopped || active === enabled) return
    active = enabled
    publish(enabled)
  }
  const settings = desktop.subscribeSettings((value) => {
    if (!online) return
    generation++
    apply(value.wireframes_experiment_enabled === true)
  })
  const connection = desktop.subscribeConnectionState((status) => {
    online = status === 'connected'
    const request = ++generation
    if (!online) return apply(false)
    void desktop.request({ type: 'getSettings' }).then(
      (result) => {
        if (request === generation)
          apply(
            result.type === 'settings' && result.settings.wireframes_experiment_enabled === true,
          )
      },
      () => {
        if (request === generation) apply(false)
      },
    )
  })
  return () => {
    stopped = true
    generation++
    settings()
    connection()
  }
}

export function revisedScreen(
  previous: PlanPreview,
  index: number,
  next: NonNullable<PlanPreview>,
) {
  if ('error' in next) return 0
  if (next.type === 'json') return Math.min(index, Math.max(0, next.document.screens.length - 1))
  if (
    !previous ||
    'error' in previous ||
    previous.type !== 'html' ||
    previous.document.id !== next.document.id
  )
    return 0
  const id = previous.document.screens[index]?.id
  return Math.max(
    0,
    next.document.screens.findIndex((screen) => screen.id === id),
  )
}

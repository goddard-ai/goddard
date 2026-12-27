import { bossListFiles, bossReadFile, type WakuClient } from '@waku/client'
import { watchBossDocument } from './plan-document'
import { parseWireframe, type Wireframe } from './wireframe'

export type PlanCompanion =
  | { type: 'json'; path: string; document: Wireframe }
  | { type: 'html'; path: string; untrustedSource: string }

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
    ? { type: 'html', path, untrustedSource: source }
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

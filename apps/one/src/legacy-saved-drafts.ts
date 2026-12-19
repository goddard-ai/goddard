import type { AgentSession, ComposerDraft, Project } from '@waku/client'
import {
  notifyDraftsChanged,
  mergeLegacyDrafts,
  populated,
  savedDraftKey,
  type SavedDraft,
} from './saved-drafts'

type Catalog = {
  projects: readonly Pick<Project, 'id' | 'kind'>[]
  sessions: readonly Pick<AgentSession, 'id' | 'project_id' | 'incognito' | 'friend_peer_id'>[]
}
const object = (value: unknown): value is Record<string, unknown> =>
  !!value && typeof value === 'object' && !Array.isArray(value)
const uuid = (value: unknown): value is string =>
  typeof value === 'string' && /^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/i.test(value)
const number = (value: unknown): value is number =>
  typeof value === 'number' && Number.isSafeInteger(value) && value >= 0
const optionalString = (value: unknown) => value == null || typeof value === 'string'
const range = (value: Record<string, unknown>) =>
  number(value.start) && number(value.end) && value.end >= value.start
function attachment(value: unknown) {
  return (
    object(value) &&
    typeof value.path === 'string' &&
    typeof value.mention === 'string' &&
    typeof value.name === 'string' &&
    typeof value.is_dir === 'boolean' &&
    typeof value.is_image === 'boolean' &&
    optionalString(value.blob_reference) &&
    optionalString(value.pasted_text_preview) &&
    (value.session_id == null || uuid(value.session_id))
  )
}
function annotation(value: unknown) {
  if (
    !object(value) ||
    !number(value.id) ||
    !uuid(value.message_id) ||
    !optionalString(value.comment) ||
    !Array.isArray(value.spans)
  )
    return false
  const { file, history } = value
  if (
    file != null &&
    !(
      object(file) &&
      typeof file.path === 'string' &&
      range(file) &&
      number(file.start_line) &&
      number(file.end_line) &&
      optionalString(file.source) &&
      (file.plan_session == null || uuid(file.plan_session))
    )
  )
    return false
  if (
    history != null &&
    !(
      object(history) &&
      uuid(history.session_id) &&
      optionalString(history.author) &&
      (history.turn == null || number(history.turn)) &&
      (history.created_at == null || number(history.created_at))
    )
  )
    return false
  return value.spans.every(
    (span) =>
      object(span) &&
      range(span) &&
      typeof span.row === 'string' &&
      number(span.index) &&
      typeof span.text === 'string' &&
      typeof span.block_break === 'boolean',
  )
}
function payload(value: unknown): value is ComposerDraft {
  return (
    object(value) &&
    (value.text === undefined || typeof value.text === 'string') &&
    (value.attachments === undefined ||
      (Array.isArray(value.attachments) && value.attachments.every(attachment))) &&
    (value.annotations === undefined ||
      (Array.isArray(value.annotations) && value.annotations.every(annotation)))
  )
}

// AppState mixes hosts. Never infer a local task from a path, title or missing session.
export function importLegacySavedDrafts(storage: Storage, state: unknown, catalog: Catalog) {
  if (
    !object(state) ||
    state.app_state_version !== 1 ||
    (state.saved_drafts !== undefined && !Array.isArray(state.saved_drafts))
  )
    throw new Error('Unsupported saved draft state.')
  const projects = new Set(catalog.projects.filter((p) => p.kind !== 'friends').map((p) => p.id))
  const sessions = new Map(catalog.sessions.map((s) => [s.id, s]))
  const groups = new Map<string, SavedDraft[]>()
  const seen = new Set<string>()
  let skipped = 0
  for (const row of state.saved_drafts ?? []) {
    if (
      !object(row) ||
      !uuid(row.id) ||
      seen.has(row.id) ||
      !uuid(row.project_id) ||
      !projects.has(row.project_id) ||
      !object(row.target) ||
      !number(row.created_at) ||
      (row.hidden !== undefined && typeof row.hidden !== 'boolean') ||
      !payload(row.draft) ||
      !populated(row.draft)
    ) {
      skipped++
      continue
    }
    const target = row.target
    let slot: string
    if (target.type === 'newSession' && target.projectId === row.project_id)
      slot = 'new:' + row.project_id
    else if (target.type === 'session' && uuid(target.sessionId)) {
      const task = sessions.get(target.sessionId)
      if (!task || task.project_id !== row.project_id || task.incognito || task.friend_peer_id) {
        skipped++
        continue
      }
      slot = task.id
    } else {
      skipped++
      continue
    }
    seen.add(row.id)
    const key = savedDraftKey('local', row.project_id, slot)
    const rows = groups.get(key) ?? []
    const { text, attachments, annotations } = row.draft
    rows.push({
      id: row.id,
      created_at: row.created_at,
      hidden: row.hidden === true,
      draft: { text, attachments, annotations },
      legacy: true,
    })
    groups.set(key, rows)
  }
  let imported = 0
  let failed = 0
  for (const [key, rows] of groups) {
    try {
      imported += mergeLegacyDrafts(storage, key, rows)
    } catch {
      failed += rows.length
    }
  }
  if (imported) notifyDraftsChanged()
  return { imported, skipped, failed }
}

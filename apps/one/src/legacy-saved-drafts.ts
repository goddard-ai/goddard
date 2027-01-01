import type { RemoteHost } from './remote-host-records'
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
export function validDraftPayload(value: unknown): value is ComposerDraft {
  return (
    object(value) &&
    (value.text === undefined || typeof value.text === 'string') &&
    (value.attachments === undefined ||
      (Array.isArray(value.attachments) && value.attachments.every(attachment))) &&
    (value.annotations === undefined ||
      (Array.isArray(value.annotations) && value.annotations.every(annotation)))
  )
}

export function originalDraftHosts(base: readonly RemoteHost[], current: readonly RemoteHost[]) {
  const original = new Map(base.map((host) => [host.id, host.transport]))
  const trusted = new Set<string>()
  for (const { id, transport } of current) {
    const previous = original.get(id)
    if (
      previous?.kind === 'ssh' &&
      transport.kind === 'ssh' &&
      previous.destination === transport.destination
    )
      trusted.add(id)
    if (
      previous?.kind === 'direct' &&
      transport.kind === 'direct' &&
      previous.address === transport.address &&
      previous.token === transport.token
    )
      trusted.add(id)
  }
  return trusted
}

type RemoteDraftHosts = { owners?: ReadonlyMap<string, string>; trusted: ReadonlySet<string>; catalogs: unknown }

// A saved draft carries UUIDs but no host. Include removed and repointed hosts
// in collision detection without granting them a destination.
function owners(local: Catalog, remote?: RemoteDraftHosts) {
  const projects = new Map<string, string | null>()
  const sessions = new Map<string, { owner: string; project: string } | null>()
  function add(
    owner: string | null,
    projectRows: readonly unknown[],
    taskRows: readonly unknown[],
  ) {
    for (const p of projectRows) {
      if (!object(p) || !uuid(p.id)) continue
      projects.set(p.id, projects.has(p.id) || p.kind === 'friends' ? null : owner)
    }
    for (const task of taskRows) {
      if (!object(task) || !uuid(task.id)) continue
      sessions.set(
        task.id,
        owner &&
          !sessions.has(task.id) &&
          uuid(task.project_id) &&
          !task.incognito &&
          !task.friend_peer_id
          ? { owner, project: task.project_id }
          : null,
      )
    }
  }
  add('local', local.projects, local.sessions)
  if (remote && object(remote.catalogs)) {
    for (const [host, catalog] of Object.entries(remote.catalogs)) {
      if (!object(catalog)) continue
      const owner = uuid(host) && remote.trusted.has(host)
        ? remote.owners ? remote.owners.get(host) ?? null : JSON.stringify(['remote', host])
        : null
      add(
        owner,
        Array.isArray(catalog.projects) ? catalog.projects : [],
        Array.isArray(catalog.sessions) ? catalog.sessions : [],
      )
    }
  }
  return { projects, sessions }
}

// AppState mixes hosts. Never infer a local task from a path, title or missing session.
export function importLegacySavedDrafts(
  storage: Storage,
  state: unknown,
  catalog: Catalog,
  source?: RemoteDraftHosts | (() => RemoteDraftHosts),
  localOwner = 'local',
) {
  if (
    !object(state) ||
    state.app_state_version !== 1 ||
    (state.saved_drafts !== undefined && !Array.isArray(state.saved_drafts))
  )
    throw new Error('Unsupported saved draft state.')
  if (
    !state.saved_drafts?.length &&
    !(Array.isArray(state.remote_submission_drafts) && state.remote_submission_drafts.length)
  )
    return { imported: 0, failed: 0, skipped: 0 }
  const remote = typeof source === 'function' ? source() : source
  const { projects, sessions } = owners(catalog, remote)
  const groups = new Map<string, SavedDraft[]>()
  const seen = new Set<string>()
  let skipped = 0
  const saved = state.saved_drafts ?? []
  const interrupted =
    remote && Array.isArray(state.remote_submission_drafts) ? state.remote_submission_drafts : []
  // GPUI keeps an existing saved copy when a checkpoint has the same ID.
  for (const [index, row] of [...saved, ...interrupted].entries()) {
    const recovery = index >= saved.length
    if (
      !object(row) ||
      !uuid(row.id) ||
      seen.has(row.id) ||
      !uuid(row.project_id) ||
      !object(row.target) ||
      !number(row.created_at) ||
      (row.hidden !== undefined && typeof row.hidden !== 'boolean') ||
      !validDraftPayload(row.draft) ||
      !populated(row.draft)
    ) {
      skipped++
      continue
    }
    const owner = projects.get(row.project_id)
    if (!owner || (recovery && (owner === 'local' || row.target.type !== 'session'))) {
      skipped++
      continue
    }
    const target = row.target
    let slot: string
    if (target.type === 'newSession' && target.projectId === row.project_id)
      slot = 'new:' + row.project_id
    else if (target.type === 'session' && uuid(target.sessionId)) {
      const task = sessions.get(target.sessionId)
      if (!task || task.project !== row.project_id || task.owner !== owner) {
        skipped++
        continue
      }
      slot = target.sessionId
    } else {
      skipped++
      continue
    }
    seen.add(row.id)
    const key = savedDraftKey(owner === 'local' ? localOwner : owner, row.project_id, slot)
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

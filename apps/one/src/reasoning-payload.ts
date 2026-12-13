import type { ActivityFileChange, ActivityItem, PayloadDescriptor, ReasoningBlock, WakuClient } from '@waku/client'
import { utf8Length } from './utf8'

/** Read a complete structured activity record before exposing it to the transcript. */
export async function readStructuredActivityPayload(
  client: WakuClient,
  sessionId: string,
  entryId: string,
  descriptor: PayloadDescriptor,
  field: 'reasoning' | 'fileChanges' | 'imageUrls',
): Promise<unknown> {
  if (descriptor.field !== field || !descriptor.available || descriptor.truncated)
    throw new Error('Activity content is unavailable.')
  let content = ''
  let offset = 0
  while (offset < descriptor.bytes) {
    const response = await client.request({
      type: 'readTranscriptPayload',
      request: {
        sessionId,
        entryId,
        field,
        expectedRevision: descriptor.revision,
        offset,
        limit: 65536,
      },
    })
    if (response.type !== 'transcriptPayload') throw new Error('Invalid activity payload.')
    const payload = response.payload
    const end = offset + utf8Length(payload.content)
    if (
      payload.entryId !== entryId ||
      payload.field !== field ||
      payload.stale ||
      payload.unavailable ||
      payload.revision !== descriptor.revision ||
      payload.offset !== offset ||
      payload.totalBytes !== descriptor.bytes ||
      end <= offset ||
      end > descriptor.bytes ||
      payload.complete !== (end === descriptor.bytes)
    )
      throw new Error('Activity content changed or is unavailable.')
    content += payload.content
    offset = end
  }
  let value: unknown
  try {
    value = JSON.parse(content)
  } catch {
    throw new Error('Invalid activity payload.')
  }
  return value
}

export async function readReasoningPayload(
  client: WakuClient,
  sessionId: string,
  entryId: string,
  descriptor: PayloadDescriptor,
): Promise<ReasoningBlock> {
  const value = await readStructuredActivityPayload(
    client,
    sessionId,
    entryId,
    descriptor,
    'reasoning',
  )
  if (!value || typeof value !== 'object') throw new Error('Invalid reasoning payload.')
  const record = value as Partial<ReasoningBlock>
  if (
    typeof record.content !== 'string' ||
    typeof record.started_at_ms !== 'number' ||
    !Number.isFinite(record.started_at_ms) ||
    typeof record.finished_at_ms !== 'number' ||
    !Number.isFinite(record.finished_at_ms)
  )
    throw new Error('Invalid reasoning payload.')
  return record as ReasoningBlock
}

export async function readFileChangesPayload(
  client: WakuClient,
  sessionId: string,
  entryId: string,
  descriptor: PayloadDescriptor,
): Promise<ActivityFileChange[]> {
  const value = await readStructuredActivityPayload(client, sessionId, entryId, descriptor, 'fileChanges')
  if (!Array.isArray(value)) throw new Error('Invalid file changes payload.')
  for (const item of value) {
    if (!item || typeof item !== 'object' || typeof item.path !== 'string')
      throw new Error('Invalid file changes payload.')
    for (const field of ['additions', 'deletions'] as const) {
      const count = item[field]
      if (count != null && (!Number.isSafeInteger(count) || count < 0))
        throw new Error('Invalid file changes payload.')
    }
    if (item.diff != null && typeof item.diff !== 'string')
      throw new Error('Invalid file changes payload.')
    if (item.status != null && !['added', 'modified', 'deleted'].includes(item.status))
      throw new Error('Invalid file changes payload.')
  }
  return value as ActivityFileChange[]
}

export async function readImageUrlsPayload(
  client: WakuClient,
  sessionId: string,
  entryId: string,
  descriptor: PayloadDescriptor,
): Promise<string[]> {
  const value = await readStructuredActivityPayload(client, sessionId, entryId, descriptor, 'imageUrls')
  if (!Array.isArray(value) || value.some((item) => typeof item !== 'string'))
    throw new Error('Invalid image URLs payload.')
  return value
}

export async function readActivityPatch(
  client: WakuClient,
  sessionId: string,
  entryId: string,
  descriptor: PayloadDescriptor,
  field: 'reasoning' | 'fileChanges' | 'imageUrls',
): Promise<Partial<ActivityItem>> {
  if (field === 'reasoning')
    return { reasoning: await readReasoningPayload(client, sessionId, entryId, descriptor) }
  if (field === 'fileChanges')
    return { file_changes: await readFileChangesPayload(client, sessionId, entryId, descriptor) }
  return { image_urls: await readImageUrlsPayload(client, sessionId, entryId, descriptor) }
}

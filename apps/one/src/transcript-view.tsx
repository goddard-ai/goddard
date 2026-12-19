import styles from './transcript-view.style'
import {
  activityDisclosureSections,
  activityDisplayTitle,
  activityHeaderTitle,
  atomVisibleText,
} from '@waku/client'
import { One, type VirtualListHandle } from 'one'
import { Markdown } from 'one/markdown'
import { VirtualList } from 'one/ui'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import type { SavedTranscript } from './transcript-data'
import { liveTranscriptRows, transcriptRows, type TranscriptRow } from './transcript-rows'
import type { LiveTranscript } from './live-transcript'
import type { QueuedMessage } from '@waku/client'
import { utf8Length } from './utf8'
import {
  assistantCopies,
  canCopyMessage,
  liveAssistantCopies,
  messageCopyText,
} from './message-copy'
import { createButton } from 'onyxia/pandacss'
import { capturePosition, positionIndex, type TranscriptPosition } from './transcript-position'
import { AttachmentPreview } from './attachment-preview'
import { ActivityDiff } from './activity-diff'
import { landingProgress } from './landing-command'
import { useSnapshot } from 'onyxia/valtio'
import { LandedNotice } from './landed-notice'
import { ActivityImage } from './activity-image'
import type { WakuClient } from '@waku/client'
import type { AgentSession } from '@waku/client'
import { forkableTurns } from './response-fork'

const CopyButton = createButton(styles.copyButton)

function CopyMessage({ content }: { content: string }) {
  const [state, setState] = useState<'idle' | 'copied' | 'error'>('idle')
  useEffect(() => {
    if (state === 'idle') return
    const timer = setTimeout(() => setState('idle'), 2000)
    return () => clearTimeout(timer)
  }, [state])
  return (
    <CopyButton
      className="message-copy"
      type="button"
      aria-label={state === 'copied' ? 'Copied' : 'Copy message'}
      onClick={() => {
        void One.Clipboard.setString(content).then(
          (copied) => setState(copied ? 'copied' : 'error'),
          () => setState('error'),
        )
      }}
    >
      {state === 'copied' ? (
        <svg
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <path d="M20 6 9 17l-5-5" />
        </svg>
      ) : (
        <svg
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <rect width="14" height="14" x="8" y="8" rx="2" ry="2" />
          <path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2" />
        </svg>
      )}
      {state === 'error' && <span role="status">Could not copy message</span>}
    </CopyButton>
  )
}

export function TranscriptView({
  client,
  data,
  live,
  disablePaging,
  onEarlier,
  loadingEarlier,
  error,
  onRetry,
  onMoreMessage,
  onMoreActivity,
  loadingPayload,
  refreshing,
  initialPosition,
  onSavePosition,
  steerPreviews = [],
  removablePreviews,
  onRemovePreview,
  revealActivityId,
  revealActivityRow,
  workspacePath,
  landingPath,
  landingCurrent,
  task,
  forking,
  forkNotice,
  onFork,
}: {
  client: WakuClient | null
  data: SavedTranscript
  live?: LiveTranscript
  disablePaging?: boolean
  onEarlier: () => void
  loadingEarlier: boolean
  error: string | null
  onRetry: () => void
  onMoreMessage: (id: string) => void
  onMoreActivity: (
    id: string,
    field: 'arguments' | 'output' | 'detail' | 'reasoning' | 'fileChanges' | 'imageUrls',
  ) => void
  loadingPayload: string | null
  refreshing: boolean
  initialPosition?: TranscriptPosition
  onSavePosition: (position: TranscriptPosition) => void
  steerPreviews?: readonly QueuedMessage[]
  removablePreviews?: ReadonlySet<string>
  onRemovePreview?: (id: string) => Promise<void>
  revealActivityId?: string
  revealActivityRow?: string
  workspacePath?: string | null
  landingPath?: string | null
  landingCurrent?: () => boolean
  task: AgentSession
  forking: boolean
  forkNotice?: string
  onFork?: (turnCount: number, turnId: string, historyGeneration: number) => void
}) {
  const [previewError, setPreviewError] = useState<string | null>(null)
  const progress = useSnapshot(landingProgress(client, task))
  const landingMessage = progress.message
  const rows = useMemo(() => {
    const result = live ? liveTranscriptRows(live) : transcriptRows(data)
    const ids = new Set(result.map((row) => row.key))
    for (const preview of steerPreviews) {
      const key = `message-${preview.id}`
      if (preview.hidden || ids.has(key)) continue
      ids.add(key)
      result.push({
        kind: 'message',
        key,
        partial: false,
        message: {
          id: preview.id,
          turn_id: null,
          role: 'user',
          content: preview.content,
          display_content: preview.display_content,
          atoms: preview.atoms,
          attachments: preview.attachments,
          created_at: preview.created_at,
          streaming: false,
        },
      })
    }
    if (landingMessage && !ids.has('message-' + landingMessage.id))
      result.push({
        kind: 'message',
        key: 'message-' + landingMessage.id,
        message: landingMessage as import('@waku/client').Message,
        partial: false,
      })
    return result
  }, [data, live, steerPreviews, landingMessage])
  const keys = useMemo(() => rows.map((row) => row.key), [rows])
  const revision = data.kind === 'window' ? data.window.revision : undefined
  const initial = useRef(initialPosition)
  const initialIndex = positionIndex(keys, initial.current, revision)
  const [followTail, setFollowTail] = useState(initialIndex === undefined)
  const list = useRef<VirtualListHandle>(null)
  const restore = useRef<'pending' | 'scrolling' | 'done'>(
    initialIndex === undefined ? 'done' : 'pending',
  )
  const position = useRef<TranscriptPosition>(
    initialIndex === undefined ? { kind: 'tail' } : initial.current!,
  )
  const savePosition = useRef(onSavePosition)
  savePosition.current = onSavePosition
  const frames = useRef(new Map<string, number>())
  const scroll = useRef({ first: 0, y: 0, followingEnd: true })
  const previousRevision = useRef(revision)
  useEffect(() => () => savePosition.current(position.current), [])
  useEffect(() => {
    if (previousRevision.current !== revision) {
      previousRevision.current = revision
      restore.current = 'done'
      setFollowTail(true)
      const saved = position.current
      const index =
        saved.kind === 'row' && saved.key.startsWith('message-') ? keys.indexOf(saved.key) : -1
      if (saved.kind === 'row' && index >= 0) {
        position.current = { ...saved, revision }
        list.current?.scrollToIndex({ index, animated: false, viewOffset: saved.viewOffset })
      } else {
        position.current = { kind: 'tail' }
        list.current?.scrollToEnd({ animated: false })
      }
    }
  }, [keys, revision])
  useEffect(() => {
    if (
      restore.current === 'pending' &&
      initial.current?.kind === 'row' &&
      !keys.includes(initial.current.key)
    ) {
      restore.current = 'done'
      position.current = { kind: 'tail' }
      setFollowTail(true)
    }
  }, [keys])
  const capture = useCallback(() => {
    if (restore.current !== 'done') return
    const { first, y, followingEnd } = scroll.current
    const next = capturePosition(
      keys,
      first,
      frames.current.get(keys[first] ?? ''),
      y,
      followingEnd,
      revision,
    )
    if (next) position.current = next
  }, [keys, revision])
  const responseCopies = useMemo(
    () => (live ? liveAssistantCopies(live) : assistantCopies(data)),
    [data, live],
  )
  const responseForks = useMemo(() => {
    const header =
      live?.session ?? (data.kind === 'legacy' ? data.session : (data.window.sessionHeader ?? null))
    const turns =
      live?.session.turns ?? (data.kind === 'legacy' ? data.session.turns : data.window.turns)
    return forkableTurns(task, header, turns)
  }, [task, data, live])
  const [expanded, setExpanded] = useState<Set<string>>(
    () =>
      new Set(
        revealActivityId && revealActivityRow
          ? [revealActivityRow, `item-${revealActivityId}`]
          : [],
      ),
  )
  const attemptedActivityPayloads = useRef(new Set<string>())
  useEffect(() => {
    if (disablePaging || refreshing || loadingPayload !== null) return
    for (const row of rows) {
      if (row.kind !== 'activity-group' || !expanded.has(row.key)) continue
      for (const { activity, payloads } of row.items) {
        if (!expanded.has(`item-${activity.id}`)) continue
        for (const field of ['fileChanges', 'imageUrls'] as const) {
          if (field === 'fileChanges' && activity.file_changes?.length) continue
          const descriptor = payloads.find((item) => item.field === field)
          if (!descriptor?.available || descriptor.truncated) continue
          const key = `${activity.id}:${field}:${descriptor.revision}`
          if (attemptedActivityPayloads.current.has(key)) continue
          attemptedActivityPayloads.current.add(key)
          onMoreActivity(activity.id, field)
          return
        }
      }
    }
  }, [rows, expanded, disablePaging, refreshing, loadingPayload, onMoreActivity])
  const renderRow = useCallback(
    (row: TranscriptRow) => {
      if (row.kind === 'activity-group') {
        const groupOpen = expanded.has(row.key)
        return (
          <div className="transcript-activity">
            <button
              type="button"
              className="activity-toggle"
              aria-expanded={groupOpen}
              onClick={() =>
                setExpanded((previous) => {
                  const next = new Set(previous)
                  if (next.has(row.key)) next.delete(row.key)
                  else next.add(row.key)
                  return next
                })
              }
            >
              {activityHeaderTitle(
                row.items.map((item) => item.activity),
                false,
              )}
            </button>
            {groupOpen && (
              <div className="activity-group-items">
                {row.items.map(({ activity, payloads }) => {
                  const itemKey = `item-${activity.id}`
                  const isOpen = expanded.has(itemKey)
                  const sections = activityDisclosureSections(activity)
                  const reasoningPayload = payloads.find((item) => item.field === 'reasoning')
                  return (
                    <div key={activity.id}>
                      <button
                        type="button"
                        className="activity-toggle"
                        aria-expanded={isOpen}
                        onClick={() => {
                          if (isOpen) {
                            for (const descriptor of payloads) {
                              if (
                                descriptor.field === 'fileChanges' ||
                                descriptor.field === 'imageUrls'
                              )
                                attemptedActivityPayloads.current.delete(
                                  `${activity.id}:${descriptor.field}:${descriptor.revision}`,
                                )
                            }
                          }
                          setExpanded((previous) => {
                            const next = new Set(previous)
                            if (next.has(itemKey)) next.delete(itemKey)
                            else next.add(itemKey)
                            return next
                          })
                        }}
                      >
                        {activityDisplayTitle(activity)}
                      </button>
                      {isOpen && (
                        <div>
                          {activity.reasoning?.content && (
                            <div className="activity-detail">
                              <pre>{activity.reasoning.content}</pre>
                            </div>
                          )}
                          {!activity.reasoning &&
                            reasoningPayload &&
                            (reasoningPayload.available && !reasoningPayload.truncated ? (
                              <button
                                className="retry-button"
                                type="button"
                                disabled={disablePaging || refreshing || loadingPayload !== null}
                                onClick={() => onMoreActivity(activity.id, 'reasoning')}
                              >
                                {loadingPayload === activity.id ? 'Loading…' : 'Load reasoning'}
                              </button>
                            ) : (
                              <div>Reasoning is unavailable.</div>
                            ))}
                          {sections.map((section) => (
                            <div className="activity-detail" key={section.kind}>
                              {section.label && <div>{section.label}</div>}
                              <pre>{section.content}</pre>
                            </div>
                          ))}
                          {!!activity.file_changes?.length && (
                            <ActivityDiff changes={activity.file_changes} />
                          )}
                          {activity.image_urls?.map((source, index) => (
                            <ActivityImage key={index} client={client} source={source} />
                          ))}
                          {payloads
                            .filter(
                              (payload) =>
                                payload.field === 'arguments' ||
                                payload.field === 'output' ||
                                payload.field === 'detail',
                            )
                            .map((payload) => {
                              const field = payload.field as 'arguments' | 'output' | 'detail'
                              const remaining = utf8Length(activity[field] ?? '') < payload.bytes
                              if (!payload.available)
                                return <div key={field}>{field} is unavailable.</div>
                              if (!remaining) return null
                              return (
                                <button
                                  className="retry-button"
                                  type="button"
                                  key={field}
                                  disabled={disablePaging || refreshing || loadingPayload !== null}
                                  onClick={() => onMoreActivity(activity.id, field)}
                                >
                                  {loadingPayload === activity.id ? 'Loading…' : `Load ${field}`}
                                </button>
                              )
                            })}
                        </div>
                      )}
                    </div>
                  )
                })}
              </div>
            )}
          </div>
        )
      }
      if (row.kind === 'reasoning') return <div className="transcript-activity">{row.content}</div>
      if (row.message === landingMessage && !row.message.notice)
        return (
          <div className="transcript-status" role="status">
            {row.message.content}
            {progress.cancel && (
              <button type="button" className="retry-button" onClick={progress.cancel}>
                Cancel queued landing
              </button>
            )}
          </div>
        )
      if (row.message.notice?.type === 'landed')
        return (
          <LandedNotice
            notice={row.message.notice}
            client={client}
            cwd={landingPath ?? workspacePath ?? null}
            current={landingCurrent}
            expanded={expanded.has(`landed-${row.message.id}`)}
            showAll={expanded.has(`landed-all-${row.message.id}`)}
            onExpandedChange={(value) =>
              setExpanded((previous) => {
                const next = new Set(previous)
                if (value) next.add(`landed-${row.message.id}`)
                else next.delete(`landed-${row.message.id}`)
                return next
              })
            }
            onShowAllChange={(value) =>
              setExpanded((previous) => {
                const next = new Set(previous)
                if (value) next.add(`landed-all-${row.message.id}`)
                else next.delete(`landed-all-${row.message.id}`)
                return next
              })
            }
          />
        )
      const content = atomVisibleText(row.message.display_content ?? row.message.content)
      return (
        <div
          data-testid="transcript-message"
          data-annotation-message={row.message.role === 'assistant' ? row.message.id : undefined}
          className={`transcript-row transcript-row-${row.message.role}`}
        >
          <div className="transcript-message">
            <Markdown source={content} />
          </div>
          {!!row.message.attachments?.length && (
            <div className={styles.attachments}>
              {row.message.attachments.map((attachment, index) => (
                <span
                  className={`${styles.attachment} ${attachment.is_image ? styles.imageAttachment : ''}`}
                  key={`${attachment.path}-${index}`}
                >
                  <AttachmentPreview client={client} attachment={attachment} transcript />
                  {!attachment.is_image && attachment.name}
                </span>
              ))}
            </div>
          )}
          {removablePreviews?.has(row.message.id) && onRemovePreview && (
            <button
              type="button"
              className="retry-button"
              onClick={() => {
                setPreviewError(null)
                void onRemovePreview(row.message.id).catch((cause) =>
                  setPreviewError(
                    cause instanceof Error ? cause.message : 'Could not remove follow-up.',
                  ),
                )
              }}
            >
              Remove
            </button>
          )}
          {removablePreviews?.has(row.message.id) && previewError && (
            <div role="alert">{previewError}</div>
          )}
          {!row.message.streaming &&
            ((canCopyMessage(row.message, row.partial) &&
              row.payload?.available !== false &&
              !row.payload?.truncated) ||
              responseCopies.has(row.message.id)) && (
              <CopyMessage
                content={responseCopies.get(row.message.id) ?? messageCopyText(row.message)}
              />
            )}
          {row.message.role === 'assistant' &&
            row.message.turn_id &&
            responseCopies.has(row.message.id) &&
            onFork && responseForks.has(row.message.turn_id) && (
              <CopyButton
                type="button"
                aria-label="Fork from response"
                disabled={forking}
                onClick={() => {
                  const header =
                    live?.session ??
                    (data.kind === 'legacy' ? data.session : data.window.sessionHeader)
                  if (header)
                    onFork(
                      responseForks.get(row.message.turn_id!)!,
                      row.message.turn_id!,
                      header.history_generation ?? 0,
                    )
                }}
              >
                <svg
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  aria-hidden="true"
                >
                  <path d="M2 12h9L21 2" />
                  <path d="M13 2h8v8" />
                  <path d="m13 14 8 8" />
                  <path d="M13 22h8v-8" />
                </svg>
              </CopyButton>
            )}
          {row.partial &&
            (row.payload?.available ? (
              <button
                className="retry-button"
                type="button"
                disabled={disablePaging || refreshing || loadingPayload !== null}
                onClick={() => onMoreMessage(row.message.id)}
              >
                {loadingPayload === row.message.id ? 'Loading…' : 'Load more'}
              </button>
            ) : (
              <div className="transcript-activity">More message content is unavailable.</div>
            ))}
        </div>
      )
    },
    [
      expanded,
      landingMessage,
      progress,
      client,
      workspacePath,
      landingPath,
      landingCurrent,
      onMoreMessage,
      onMoreActivity,
      loadingPayload,
      responseCopies,
      responseForks,
      data,
      live,
      forking,
      onFork,
      refreshing,
      disablePaging,
      removablePreviews,
      onRemovePreview,
      previewError,
    ],
  )
  const hasEarlier = data.kind === 'window' && data.window.hasMoreBefore
  return (
    <div className="transcript-surface">
      {forkNotice && (
        <div className="transcript-status" role="status">
          {forkNotice}
        </div>
      )}
      {(error || refreshing) && (
        <div className="transcript-status" role="status">
          <span>{error ?? 'Refreshing task…'}</span>
          {error && (
            <button className="retry-button" type="button" onClick={onRetry}>
              Retry
            </button>
          )}
        </div>
      )}
      <VirtualList
        ref={list}
        items={rows}
        itemKey={(row) => row.key}
        renderItem={renderRow}
        estimatedRowHeight={80}
        initialIndex={initialIndex}
        followEnd={followTail}
        onRange={({ first }) => {
          scroll.current.first = first
          capture()
        }}
        onRowFrame={(index, frame) => {
          const key = keys[index]
          if (!key) return
          frames.current.set(key, frame.y)
          if (
            restore.current === 'pending' &&
            initial.current?.kind === 'row' &&
            key === initial.current.key &&
            list.current
          ) {
            restore.current = 'scrolling'
            list.current.scrollToIndex({
              index,
              animated: false,
              viewOffset: initial.current.viewOffset,
            })
          } else capture()
        }}
        onScroll={(event) => {
          if (event.phase !== 'scroll') return
          if (restore.current === 'scrolling') {
            restore.current = 'done'
            setFollowTail(true)
          }
          scroll.current.y = event.offset.y
          scroll.current.followingEnd = event.followingEnd
          capture()
        }}
        style={{ flex: 1, minHeight: 0 }}
        header={
          hasEarlier ? (
            <button
              className="retry-button"
              type="button"
              onClick={onEarlier}
              disabled={disablePaging || refreshing || loadingEarlier}
            >
              {loadingEarlier ? 'Loading…' : 'Load earlier messages'}
            </button>
          ) : null
        }
        empty={<div className="empty-state">No messages yet</div>}
      />
    </div>
  )
}

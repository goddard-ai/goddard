import { activityDisclosureSections, activityDisplayTitle, atomVisibleText } from '@waku/client'
import { Markdown } from 'one/markdown'
import { VirtualList } from 'one/ui'
import { useCallback, useMemo, useState } from 'react'
import type { SavedTranscript } from './transcript-data'
import { transcriptRows, type TranscriptRow } from './transcript-rows'
import { utf8Length } from './utf8'

export function TranscriptView({ data, onEarlier, loadingEarlier, error, onMoreMessage, onMoreActivity, loadingPayload }: {
  data: SavedTranscript
  onEarlier: () => void
  loadingEarlier: boolean
  error: string | null
  onMoreMessage: (id: string) => void
  onMoreActivity: (id: string, field: 'arguments' | 'output' | 'detail') => void
  loadingPayload: string | null
}) {
  const rows = useMemo(() => transcriptRows(data), [data])
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set())
  const renderRow = useCallback((row: TranscriptRow) => {
    if (row.kind === 'activity') {
      const isOpen = expanded.has(row.activity.id)
      const sections = activityDisclosureSections(row.activity)
      return <div className="transcript-activity">
        <button type="button" className="activity-toggle" aria-expanded={isOpen} onClick={() => setExpanded((previous) => {
          const next = new Set(previous)
          if (next.has(row.activity.id)) next.delete(row.activity.id)
          else next.add(row.activity.id)
          return next
        })}>{activityDisplayTitle(row.activity)}</button>
        {isOpen && <div>
          {sections.map((section) => <div className="activity-detail" key={section.kind}>
            {section.label && <div>{section.label}</div>}
            <pre>{section.content}</pre>
          </div>)}
          {row.payloads.filter((payload) => payload.field === 'arguments' || payload.field === 'output' || payload.field === 'detail').map((payload) => {
            const field = payload.field as 'arguments' | 'output' | 'detail'
            const remaining = utf8Length(row.activity[field] ?? '') < payload.bytes
            if (!remaining) return null
            return payload.available
              ? <button className="retry-button" type="button" key={field} disabled={loadingPayload !== null} onClick={() => onMoreActivity(row.activity.id, field)}>{loadingPayload === row.activity.id ? 'Loading…' : `Load ${field}`}</button>
              : <div key={field}>{field} is unavailable.</div>
          })}
        </div>}
      </div>
    }
    if (row.kind === 'reasoning') return <div className="transcript-activity">{row.content}</div>
    const content = atomVisibleText(row.message.display_content ?? row.message.content)
    return <div data-testid="transcript-message" className={`transcript-row transcript-row-${row.message.role}`}>
      <div className="transcript-message"><Markdown source={content} /></div>
      {row.partial && (row.payload?.available
        ? <button className="retry-button" type="button" disabled={loadingPayload !== null} onClick={() => onMoreMessage(row.message.id)}>{loadingPayload === row.message.id ? 'Loading…' : 'Load more'}</button>
        : <div className="transcript-activity">More message content is unavailable.</div>)}
    </div>
  }, [expanded, onMoreMessage, onMoreActivity, loadingPayload])
  const hasEarlier = data.kind === 'window' && data.window.hasMoreBefore
  return <VirtualList
    items={rows}
    itemKey={(row) => row.key}
    renderItem={renderRow}
    estimatedRowHeight={80}
    followEnd
    style={{ flex: 1, minHeight: 0 }}
    header={hasEarlier ? <button className="retry-button" type="button" onClick={onEarlier} disabled={loadingEarlier}>{loadingEarlier ? 'Loading…' : 'Load earlier messages'}</button> : null}
    footer={error ? <div role="status" className="error-message">{error}</div> : null}
    empty={<div className="empty-state">No messages yet</div>}
  />
}

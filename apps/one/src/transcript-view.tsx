import { activityDisplayTitle, atomVisibleText } from '@waku/client'
import { Markdown } from 'one/markdown'
import { VirtualList } from 'one/ui'
import { useCallback, useMemo } from 'react'
import type { SavedTranscript } from './transcript-data'
import { transcriptRows, type TranscriptRow } from './transcript-rows'

export function TranscriptView({ data, onEarlier, loadingEarlier, error, onMoreMessage, loadingPayload }: {
  data: SavedTranscript
  onEarlier: () => void
  loadingEarlier: boolean
  error: string | null
  onMoreMessage: (id: string) => void
  loadingPayload: string | null
}) {
  const rows = useMemo(() => transcriptRows(data), [data])
  const renderRow = useCallback((row: TranscriptRow) => {
    if (row.kind === 'activity') return <div className="transcript-activity">{activityDisplayTitle(row.activity)}</div>
    if (row.kind === 'reasoning') return <div className="transcript-activity">{row.content}</div>
    const content = atomVisibleText(row.message.display_content ?? row.message.content)
    return <div data-testid="transcript-message" className={`transcript-row transcript-row-${row.message.role}`}>
      <div className="transcript-message"><Markdown source={content} /></div>
      {row.partial && (row.payload?.available
        ? <button className="retry-button" type="button" disabled={loadingPayload !== null} onClick={() => onMoreMessage(row.message.id)}>{loadingPayload === row.message.id ? 'Loading…' : 'Load more'}</button>
        : <div className="transcript-activity">More message content is unavailable.</div>)}
    </div>
  }, [onMoreMessage, loadingPayload])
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

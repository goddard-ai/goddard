import type { TranscriptWindow } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'
import { findLoadedTranscript } from './legacy-transcript-find'
import {
  mergeLiveTranscriptMatches,
  type FindMatch,
  type LiveFindSnapshot,
} from './live-transcript-find'
import { transcriptMatchLimit } from './transcript-find-pages'
import { utf8Length } from './utf8'

export async function findWindowMessages(
  window: TranscriptWindow,
  query: string,
  active: () => boolean,
) {
  const result = await findLoadedTranscript({ kind: 'window', window }, query, active)
  if (!result || !active()) return null
  const covered = new Map<string, number>()
  for (const { data } of window.entries) {
    if (data.kind !== 'message') continue
    const { message } = data
    // Raw offsets cannot address a hidden message or a display override.
    covered.set(
      message.id,
      message.hidden || message.display_content != null ? Infinity : utf8Length(message.content),
    )
  }
  return { ...result, covered }
}

type Loaded = Awaited<ReturnType<typeof findWindowMessages>>
export type TranscriptTotals = {
  loaded: number
  limited: boolean
  retained: number
  partial: boolean
}

export function transcriptGroups(
  loaded: Loaded,
  saved: FindMatch[],
  savedComplete: boolean,
  live: LiveFindSnapshot | null,
  windowed: boolean,
) {
  if (!windowed) {
    const all = mergeLiveTranscriptMatches(saved, live)
    const matches = all.slice(0, transcriptMatchLimit)
    return {
      matches,
      totals: {
        loaded: matches.length,
        limited: !savedComplete || live?.complete === false || all.length > matches.length,
        retained: 0,
        partial: false,
      },
    }
  }
  const retained = saved.filter((match) => {
    if (match.field !== 'content' && match.field !== 'displayContent') return true
    const bytes = loaded?.covered.get(match.entryId)
    return bytes == null || (match.offset ?? 0) + (match.len ?? 0) > bytes
  })
  const local = mergeLiveTranscriptMatches(loaded?.matches ?? [], live)
  const messages = local.filter((match) => match.field !== 'output')
  const other = mergeLiveTranscriptMatches(retained, live).filter(
    (match) => !match.live || match.field === 'output',
  )
  const matches = (messages.length ? messages : other).slice(0, transcriptMatchLimit)
  // Rust cycles the rendered matches when present. When only retained
  // matches exist, reveal them via Around without a local selection.
  return {
    matches,
    totals: {
      loaded: Math.min(messages.length, transcriptMatchLimit),
      limited:
        loaded?.complete === false ||
        live?.complete === false ||
        messages.length > transcriptMatchLimit,
      retained: other.length ? Math.max(saved.length, other.length) : 0,
      partial: !savedComplete,
    },
  }
}

export function transcriptFindStatus(
  locale: DesktopLocale,
  query: string,
  loading: boolean,
  selected: number,
  totals: TranscriptTotals,
) {
  if (!query) return ''
  if (!totals.loaded && !totals.retained)
    return desktopText(locale, loading ? 'find.searching' : 'find.no_results')
  const local = String(totals.loaded) + (totals.limited ? '+' : '')
  const remote = totals.retained ? ' +' + totals.retained + (totals.partial ? '+' : '') : ''
  return desktopText(locale, 'find.result_count', {
    current: totals.loaded ? selected + 1 : 0,
    total: local + remote,
  })
}

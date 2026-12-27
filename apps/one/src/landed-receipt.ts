import type { TranscriptNotice } from '@waku/client'
import { desktopText, type DesktopLocale } from './desktop-language'

export function landedReceipt(
  locale: DesktopLocale,
  notice: Extract<TranscriptNotice, { type: 'landed' }>,
  showAll: boolean,
) {
  const count = notice.commits.length
  const total = notice.ahead
  const more = count > 5
  return {
    title: desktopText(locale, 'transcript.landed', { base: notice.base }),
    commits: showAll ? notice.commits : notice.commits.slice(0, 5),
    toggle: !more
      ? null
      : showAll
        ? desktopText(locale, 'transcript.show_fewer_commits')
        : desktopText(locale, 'transcript.show_more_commits', { count: count - 5 }),
    remainder:
      total <= count
        ? null
        : !more
          ? desktopText(locale, 'transcript.landed_more', { count: total - count })
          : showAll
            ? desktopText(locale, 'transcript.showing_first_commits', { count, total })
            : null,
  }
}

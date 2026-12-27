import type { CommitEntry } from '@waku/client'

// The card reflows hard-wrapped paragraphs. Copy keeps the message's original wrapping.
export function commitBody(body: string) {
  return body
    .replace(/\r\n/g, '\n')
    .split('\n\n')
    .map((paragraph) => paragraph.replace(/\n$/, '').replaceAll('\n', ' '))
    .join('\n\n')
}

export function commitClipboardMessage(commit: Pick<CommitEntry, 'subject' | 'body'>) {
  const body = commit.body.trim()
  return body ? commit.subject + '\n\n' + body : commit.subject
}

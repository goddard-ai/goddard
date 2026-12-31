import { DesktopLanguage, desktopText } from './desktop-language'
import { GitPanelEnabled } from './git-panel-toggle'
import type { CommitEntry, CustomCommand, Message, ReferenceContext, TranscriptWindow, WakuClient } from '@waku/client'
import { One } from 'one'
import { Tooltip } from 'one/ui'
import { Markdown } from 'one/markdown'
import { displayMessage } from './message-display'
import { sentPasteLinks, sentPasteScheme, type SentPaste } from './sent-paste'
import { GuidedMarkdown } from './guided-markdown'
import { useContext, useEffect, useMemo, useState } from 'react'
import { isRunnableCodeLanguage, codeBlockCommand } from './code-block-command'
import { transcriptCodeBlocks } from './transcript-code-blocks'
import { resolveTranscriptCommits, transcriptHashKey, transcriptCommitCandidates, transcriptCommitCheckout, transcriptCommitLinks, transcriptCommitScheme } from './transcript-commit-reference'
import styles from './transcript-code-block.style'

export function TranscriptMarkdown({ source, pasteMessage, onSentPaste, run, onLinkPress, commitClient, commitCwd, commitContext, commitWindow, commitTurnId, onCommit }: {
  source: string
  pasteMessage?: Message
  onSentPaste?: (paste: SentPaste) => void
  onLinkPress?: (target: string) => void
  run?: (command: CustomCommand, code: string) => void
  commitClient?: WakuClient
  commitCwd?: string
  commitContext?: ReferenceContext
  commitWindow?: TranscriptWindow
  commitTurnId?: string
  onCommit?: (cwd: string, entry: CommitEntry) => void
}) {
  const enabled = useContext(GitPanelEnabled)
  const candidates = useMemo(
    () => enabled && commitClient && commitCwd ? transcriptCommitCandidates(source) : [],
    [enabled, source, commitClient, commitCwd],
  )
  // Streaming edits can move a link without changing which hashes need confirmation.
  const hashes = useMemo(() => transcriptHashKey(candidates), [candidates])
  const lookup = useMemo(() => {
    if (!hashes || !commitClient || !commitCwd) return null
    return {
      client: commitClient, cwd: commitCwd, context: commitContext,
      window: commitWindow, turnId: commitTurnId, hashes,
    }
  }, [hashes, commitClient, commitCwd, commitContext, commitWindow, commitTurnId])
  const [resolved, setResolved] = useState<{
    lookup: NonNullable<typeof lookup>; cwd: string; entries: Map<string, CommitEntry>
  } | null>(null)
  useEffect(() => {
    if (!lookup) return
    let generation = 0
    const confirm = async (current: () => boolean) => {
      const clipped = lookup.window && lookup.turnId
        ? { window: lookup.window, turnId: lookup.turnId, current }
        : undefined
      const cwd = await transcriptCommitCheckout(lookup.client, lookup.cwd, lookup.context, clipped)
      await resolveTranscriptCommits(lookup.client, cwd, lookup.hashes, current, (entries) => {
        setResolved({ lookup, cwd, entries })
      })
    }
    const stop = lookup.client.subscribeConnectionState((state) => {
      const visit = ++generation
      if (state === 'connected') void confirm(() => visit === generation).catch(() => {})
      else setResolved(null)
    })
    return () => { generation++; stop() }
  }, [lookup])
  const confirmed = resolved?.lookup === lookup ? resolved : null
  const pastes = useMemo(() => {
    if (!pasteMessage) return
    const display = displayMessage(pasteMessage)
    return sentPasteLinks(pasteMessage.id, display.text, display.atoms)
  }, [pasteMessage])
  const markdown = pastes?.markdown ?? source
  const originalParts = useMemo(() => transcriptCodeBlocks(markdown), [markdown])
  const parts = useMemo(() => confirmed ? originalParts.map((part) => part.code ? part : {
    ...part,
    source: transcriptCommitLinks(part.source, candidates, confirmed.entries, part.offset),
  }) : originalParts, [originalParts, confirmed, candidates])
  function openLink(target: string) {
    if (target.startsWith(sentPasteScheme)) {
      const paste = pastes?.targets.get(target)
      if (paste) onSentPaste?.(paste)
      return
    }
    if (!target.startsWith(transcriptCommitScheme)) return onLinkPress?.(target)
    const entry = confirmed?.entries.get(target.slice(transcriptCommitScheme.length))
    if (entry && confirmed?.lookup.client.connected) onCommit?.(confirmed.cwd, entry)
  }
  return parts.map((part) => part.code
    ? <CodeBlock key={part.offset} source={part.source} {...part.code} run={run} />
    : part.source.trim() && <GuidedMarkdown key={part.offset} onLinkPress={onLinkPress || onCommit || pastes ? openLink : undefined} source={(part.referencePrefix ?? '') + part.source} />)
}

function CodeBlock({ source, language, text, run }: {
  source: string
  language: string
  text: string
  run?: (command: CustomCommand, code: string) => void
}) {
  const [copyState, setCopyState] = useState<'copied' | 'failed'>()
  const locale = useContext(DesktopLanguage)
  const runLabel = desktopText(locale, 'code_block.run_in_terminal')
  const copyLabel = copyState === 'copied' ? desktopText(locale, 'common.copied') : copyState === 'failed' ? 'Could not copy code' : desktopText(locale, 'common.copy_code')
  return (
    <div className={styles.block}>
      <Markdown source={source} />
      <div className={styles.actions}>
        {run && isRunnableCodeLanguage(language) && (
          <Tooltip.Root>
            <Tooltip.Trigger
              className={styles.button}
              aria-label={runLabel}
              onClick={() => {
                const command = codeBlockCommand(language, text)
                if (command) run(command, text)
              }}
            >
              <svg width="11" height="11" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                <path d="M6 3l15 9-15 9z" />
              </svg>
            </Tooltip.Trigger>
            <Tooltip.Popup className={styles.tooltip}>{runLabel}</Tooltip.Popup>
          </Tooltip.Root>
        )}
        <Tooltip.Root>
          <Tooltip.Trigger
            className={styles.button}
            aria-label={copyLabel}
            onClick={() => void One.Clipboard.setString(text).then(
              (copied) => setCopyState(copied ? 'copied' : 'failed'),
              () => setCopyState('failed'),
            )}
          >
            <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
              {copyState === 'copied' ? <path d="m4 12 5 5L20 6" /> : (
                <>
                  <rect x="8" y="8" width="12" height="12" rx="2" />
                  <path d="M16 4H6a2 2 0 0 0-2 2v10" />
                </>
              )}
            </svg>
          </Tooltip.Trigger>
          <Tooltip.Popup className={styles.tooltip}>{copyLabel}</Tooltip.Popup>
        </Tooltip.Root>
      </div>
    </div>
  )
}

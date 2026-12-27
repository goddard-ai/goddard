import { GitPanelEnabled } from './git-panel-toggle'
import type { CommitEntry, CustomCommand, ReferenceContext, TranscriptWindow, WakuClient } from '@waku/client'
import { One } from 'one'
import { Tooltip } from 'one/ui'
import { Markdown } from 'one/markdown'
import { useContext, useEffect, useMemo, useState } from 'react'
import { isRunnableCodeLanguage, codeBlockCommand } from './code-block-command'
import { transcriptCodeBlocks } from './transcript-code-blocks'
import { readTranscriptCommit, transcriptCommitCandidates, transcriptCommitCheckout, transcriptCommitLinks, transcriptCommitScheme } from './transcript-commit-reference'
import styles from './transcript-code-block.style'

export function TranscriptMarkdown({ source, run, onLinkPress, commitClient, commitCwd, commitContext, commitWindow, commitTurnId, onCommit }: {
  source: string
  onLinkPress?: (target: string) => void
  run?: (command: CustomCommand) => void
  commitClient?: WakuClient
  commitCwd?: string
  commitContext?: ReferenceContext
  commitWindow?: TranscriptWindow
  commitTurnId?: string
  onCommit?: (cwd: string, entry: CommitEntry) => void
}) {
  const enabled = useContext(GitPanelEnabled)
  const lookup = useMemo(() => {
    if (!enabled || !commitClient || !commitCwd) return null
    const candidates = transcriptCommitCandidates(source)
    return candidates.length ? {
      client: commitClient, cwd: commitCwd, context: commitContext,
      window: commitWindow, turnId: commitTurnId, candidates,
    } : null
  }, [enabled, source, commitClient, commitCwd, commitContext, commitWindow, commitTurnId])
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
      const entries = new Map<string, CommitEntry>()
      const hashes = [...new Set(lookup.candidates.map((candidate) => candidate.sha))].slice(0, 12)
      for (const sha of hashes) {
        if (!current()) return
        try {
          const entry = await readTranscriptCommit(lookup.client, cwd, sha)
          if (entry) entries.set(sha, entry)
        } catch {
          // Git may not know this hexadecimal token.
        }
      }
      if (current()) setResolved({ lookup, cwd, entries })
    }
    const stop = lookup.client.subscribeConnectionState((state) => {
      const visit = ++generation
      if (state === 'connected') void confirm(() => visit === generation).catch(() => {})
      else setResolved(null)
    })
    return () => { generation++; stop() }
  }, [lookup])
  const confirmed = resolved?.lookup === lookup ? resolved : null
  const originalParts = useMemo(() => transcriptCodeBlocks(source), [source])
  const parts = useMemo(() => confirmed ? originalParts.map((part) => part.code ? part : {
    ...part,
    source: transcriptCommitLinks(part.source, confirmed.lookup.candidates, confirmed.entries, part.offset),
  }) : originalParts, [originalParts, confirmed])
  function openLink(target: string) {
    if (!target.startsWith(transcriptCommitScheme)) return onLinkPress?.(target)
    const entry = confirmed?.entries.get(target.slice(transcriptCommitScheme.length))
    if (entry && confirmed?.lookup.client.connected) onCommit?.(confirmed.cwd, entry)
  }
  return parts.map((part) => part.code
    ? <CodeBlock key={part.offset} source={part.source} {...part.code} run={run} />
    : part.source.trim() && <Markdown key={part.offset} onLinkPress={onLinkPress || onCommit ? openLink : undefined} source={(part.referencePrefix ?? '') + part.source} />)
}

function CodeBlock({ source, language, text, run }: {
  source: string
  language: string
  text: string
  run?: (command: CustomCommand) => void
}) {
  const [copyState, setCopyState] = useState<'copied' | 'failed'>()
  const copyLabel = copyState === 'copied' ? 'Copied' : copyState === 'failed' ? 'Could not copy code' : 'Copy code'
  return (
    <div className={styles.block}>
      <Markdown source={source} />
      <div className={styles.actions}>
        {run && isRunnableCodeLanguage(language) && (
          <Tooltip.Root>
            <Tooltip.Trigger
              className={styles.button}
              aria-label="Run in terminal"
              onClick={() => {
                const command = codeBlockCommand(language, text)
                if (command) run(command)
              }}
            >
              <svg width="11" height="11" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                <path d="M6 3l15 9-15 9z" />
              </svg>
            </Tooltip.Trigger>
            <Tooltip.Popup className={styles.tooltip}>Run in terminal</Tooltip.Popup>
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

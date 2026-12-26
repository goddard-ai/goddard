import type { CommitEntry, CustomCommand, ReferenceContext, WakuClient } from '@waku/client'
import { One } from 'one'
import { Tooltip } from 'one/ui'
import { Markdown } from 'one/markdown'
import { useEffect, useMemo, useState } from 'react'
import { isRunnableCodeLanguage, codeBlockCommand } from './code-block-command'
import { transcriptCodeBlocks } from './transcript-code-blocks'
import { transcriptCommitCandidates, transcriptCommitCheckout, transcriptCommitLinks, transcriptCommitScheme } from './transcript-commit-reference'
import styles from './transcript-code-block.style'

export function TranscriptMarkdown({ source, run, onLinkPress, commitClient, commitCwd, commitContext, onCommit }: {
  source: string
  onLinkPress?: (target: string) => void
  run?: (command: CustomCommand) => void
  commitClient?: WakuClient
  commitCwd?: string
  commitContext?: ReferenceContext
  onCommit?: (cwd: string, entry: CommitEntry) => void
}) {
  const lookup = useMemo(() => {
    if (!commitClient || !commitCwd) return null
    const candidates = transcriptCommitCandidates(source)
    return candidates.length ? { client: commitClient, cwd: commitCwd, context: commitContext, candidates } : null
  }, [source, commitClient, commitCwd, commitContext])
  const [resolved, setResolved] = useState<{
    lookup: NonNullable<typeof lookup>; cwd: string; entries: Map<string, CommitEntry>
  } | null>(null)
  useEffect(() => {
    if (!lookup?.client.connected) return
    let active = true
    const stop = lookup.client.subscribeConnectionState((state) => {
      if (state !== 'connected') {
        active = false
        setResolved(null)
      }
    })
    void (async () => {
      const cwd = await transcriptCommitCheckout(lookup.client, lookup.cwd, lookup.context)
      const entries = new Map<string, CommitEntry>()
      const hashes = [...new Set(lookup.candidates.map((candidate) => candidate.sha))].slice(0, 12)
      for (const sha of hashes) {
        if (!active) return
        try {
          const result = await lookup.client.request({
            type: 'workspace', operation: { type: 'commitEntry', cwd, sha },
          })
          if (result.type === 'workspace' && result.result.type === 'commitEntry' &&
              result.result.entry.sha.toLowerCase().startsWith(sha))
            entries.set(sha, result.result.entry)
        } catch {
          // Git may not know this hexadecimal token.
        }
      }
      if (active) setResolved({ lookup, cwd, entries })
    })().catch(() => {})
    return () => { active = false; stop() }
  }, [lookup])
  const confirmed = resolved?.lookup === lookup ? resolved : null
  const parts = useMemo(() => transcriptCodeBlocks(confirmed
    ? transcriptCommitLinks(source, confirmed.lookup.candidates, confirmed.entries)
    : source), [source, confirmed])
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

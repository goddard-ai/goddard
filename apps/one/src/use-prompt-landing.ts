import { createContext, useContext, useLayoutEffect, useMemo, useRef, useState } from 'react'
import type { VirtualListHandle } from 'one'
import {
  handoffPrompt,
  promptEndSpace,
  promptLanding,
  sentPromptIndex,
  watchPromptSubmissions,
  type SentPrompt,
} from './prompt-landing'
import { firstLiveTurnRow, transcriptFollowEnd, watchesLiveTurn } from './transcript-position'
import type { PresentedRow } from './transcript-tail'

export const PromptPosition = createContext({ compactOnSend: false, keepScrollOnSend: false })

type Input = {
  client: object | null
  task: string
  rows: readonly PresentedRow[]
  keys: readonly string[]
  tailTurn?: string
  historical: boolean
  latest?: () => void
  viewport: { height: number; content: number; offset: number; first: number; tail: boolean }
  frames: ReadonlyMap<string, { height: number; y: number }>
  list: { current: VirtualListHandle | null }
  follow: () => void
}
type Anchor = { key: string | null; space: number; provisional: boolean }

export function usePromptLanding(input: Input) {
  const settings = useContext(PromptPosition)
  const { client, task, rows, keys, tailTurn, historical, viewport, frames, list } = input
  const pending = useRef<{ prompt: SentPrompt; top: boolean } | null>(null)
  const [anchor, setAnchor] = useState<Anchor | null>(null)
  const following = useRef(false)
  const listener = useRef<(prompt: SentPrompt, resume?: 'top' | 'tail') => void>(() => {})
  listener.current = (prompt, resume) => {
    const start = firstLiveTurnRow(rows, tailTurn)
    const watching =
      !historical &&
      watchesLiveTurn(
        start,
        viewport.first,
        frames.get(keys[start] ?? '')?.y,
        viewport.offset,
        viewport.height,
      )
    const atTail = historical
      ? false
      : viewport.height && viewport.content
        ? viewport.content - viewport.height - viewport.offset <= transcriptFollowEnd.threshold
        : undefined
    const mode = resume ?? promptLanding(settings, prompt.hidden, atTail, !viewport.tail, watching)
    pending.current = mode === 'hold' ? null : { prompt, top: mode === 'top' }
  }
  const latest = useRef(input.latest)
  latest.current = input.latest
  useLayoutEffect(() => {
    if (!client) return
    const unsubscribe = watchPromptSubmissions(
      client,
      task,
      (prompt, resume) => listener.current(prompt, resume),
      (prompt) => {
        const request = pending.current
        if (request?.prompt !== prompt || !latest.current) return
        handoffPrompt(client, task, prompt, request.top ? 'top' : 'tail')
        latest.current()
      },
    )
    return () => {
      unsubscribe()
      pending.current = null
      following.current = false
    }
  }, [client, task])

  // Waiting for the exact daemon row also handles lost acknowledgements, while
  // a rejected prompt cannot move the viewport on an unrelated refresh.
  useLayoutEffect(() => {
    const request = pending.current
    if (!request || historical) return
    const { prompt, top } = request
    const index = sentPromptIndex(rows, prompt)
    if (index < 0 && (!prompt.hidden || tailTurn !== prompt.turnId)) return
    pending.current = null
    following.current = true
    input.follow()
    setAnchor({ key: top ? keys[index]! : null, space: top ? viewport.height : 0, provisional: top })
  }, [rows, historical, tailTurn, client, task])

  const anchorKey = anchor?.key
  const index = useMemo(() => (anchorKey ? keys.indexOf(anchorKey) : -1), [anchorKey, keys])
  const measure = useRef(() => {})
  measure.current = () => {
    if (!anchor?.key || index < 0 || viewport.height <= 0) return
    const space = promptEndSpace(
      keys,
      index,
      frames,
      viewport.height,
      anchor.provisional ? undefined : anchor.space,
    )
    const provisional = space === undefined
    const height = space ?? viewport.height
    if (height !== anchor.space || provisional !== anchor.provisional)
      setAnchor((current) => (current === anchor ? { ...anchor, space: height, provisional } : current))
  }
  const frame = useRef<number | null>(null)
  function remeasure() {
    if (!anchor?.key || frame.current !== null) return
    frame.current = requestAnimationFrame(() => {
      frame.current = null
      measure.current()
    })
  }
  useLayoutEffect(
    () => () => {
      if (frame.current !== null) cancelAnimationFrame(frame.current)
      frame.current = null
    },
    [],
  )
  useLayoutEffect(() => {
    if (!anchor) return
    if (anchor.key && index < 0) {
      setAnchor(null)
      return
    }
    if (following.current) {
      if (anchor.provisional && index >= 0) list.current?.scrollToIndex({ index, animated: false })
      else list.current?.scrollToEnd({ animated: false })
    }
    if (!anchor.key) setAnchor(null)
  }, [anchor, index, list])
  useLayoutEffect(() => {
    measure.current()
  }, [anchor, keys, index])
  function interrupt() {
    pending.current = null
    following.current = false
  }
  return { space: index < 0 ? 0 : (anchor?.space ?? 0), remeasure, interrupt }
}

import type { AgentSession } from '@waku/client'
import { TextArea } from 'one/ui'
import { useSnapshot } from 'onyxia/valtio'
import { useEffect, useRef } from 'react'
import { css } from '../styled-system/css/index.mjs'
import type { createComposerDraftStore } from './composer-draft-store'

type Store = ReturnType<typeof createComposerDraftStore>

export function Composer({ task, store }: { task: AgentSession; store: Store }) {
  const state = useSnapshot(store)
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  const slot = state.drafts[task.id]
  const rich = Boolean(slot?.draft.attachments?.length || slot?.draft.annotations?.length)
  const editable = (state.status === 'ready' || state.status === 'disabled') && !rich
  useEffect(() => () => {
    if (timer.current !== undefined) clearTimeout(timer.current)
    void store.save(task).catch(() => {})
  }, [store, task.id])
  const message = rich ? 'This draft contains attachments or annotations that are not available here yet.'
    : state.status === 'error' ? state.error
    : slot?.error ? `Could not save draft: ${slot.error}`
    : state.status === 'disabled' ? 'Draft synchronization is disabled.'
    : 'Sending is not available yet.'
  return <div className={css({ width: '100%', maxWidth: '800px', marginInline: 'auto', padding: '0 20px 16px' })}>
    <div className={css({ borderRadius: '18px', border: '1px solid var(--hairline)', background: 'var(--composer)', padding: '10px 14px' })}>
      <TextArea aria-label="Message" value={slot?.draft.text ?? ''} readOnly={!editable} placeholder="Message…" onValueChange={(text) => {
        store.edit(task, text)
        if (timer.current !== undefined) clearTimeout(timer.current)
        timer.current = setTimeout(() => { timer.current = undefined; void store.save(task).catch(() => {}) }, 500)
      }} className={css({ width: '100%', minHeight: '56px', background: 'transparent', border: '0', color: 'var(--text)', font: 'inherit' })} />
      <div className={css({ color: 'var(--text-secondary)', fontSize: '12px', marginTop: '8px' })} role="status">{message}</div>
      {(state.status === 'error' || slot?.error) && <button className="retry-button" type="button" onClick={() => {
        if (state.status === 'error') void store.load()
        else void store.save(task).catch(() => {})
      }}>Retry</button>}
    </div>
  </div>
}

import type { WakuClient } from '@waku/client'
import { Tooltip } from 'one/ui'
import { useSnapshot } from 'onyxia/valtio'
import { DesktopLanguage } from './desktop-language'
import { promptText, shortLabel, suggestedPrompts } from './suggested-prompts'
import { useContext, createContext, useState, useRef, useLayoutEffect } from 'react'
import { createPlanApprovals, finalizePlan } from './plan-approval'
import { usePlanDocument } from './plan-panel'
import type { PlanDocument } from './plan-document'
import styles from './plan-approval-ui.style'

export function usePlanApproval(
  client: WakuClient | null,
  session: string | null,
  path: string | null,
  prompt: string,
  reveal: () => void,
  handoff: (client: WakuClient) => void,
) {
  const [lookup] = useState(createPlanApprovals)
  const state = lookup(client, session, path)
  const { refresh, pending, finalized, error } = useSnapshot(state)
  const document = usePlanDocument(client, session, path, refresh)
  const displayed = useRef<PlanDocument | null>(null)
  const current = useRef<PlanDocument | null>(null)
  useLayoutEffect(() => {
    current.current = document
    return () => {
      current.current = null
      if (displayed.current === document) displayed.current = null
    }
  }, [document, state])
  return {
    document,
    displayed,
    refresh,
    approval: {
      client,
      session,
      path,
      prompt,
      pending,
      finalized,
      error,
      approve() {
        if (!client || !session || !path || current.current !== document) return
        void finalizePlan(
          state,
          client,
          session,
          path,
          document,
          displayed.current,
          refresh,
          reveal,
        ).then((approved) => {
          if (approved) handoff(client)
        })
      },
    },
  }
}

export const PlanApprovalContext = createContext<
  ReturnType<typeof usePlanApproval>['approval'] | null
>(null)

export function PlanApprovalChip({
  approve,
  shortcut,
  error,
  disabled,
}: {
  approve: () => void
  shortcut: boolean
  error: string
  disabled: boolean
}) {
  const locale = useContext(DesktopLanguage)
  const choices = useSnapshot(suggestedPrompts.state)
  const label = promptText(locale, 'approve-plan', choices.overrides).label
  return (
    <div className={styles.row}>
      <Tooltip.Root>
        <Tooltip.Trigger className={styles.chip} disabled={disabled} onClick={approve}>
          <svg
            width="11"
            height="11"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8z" />
          </svg>
          {shortLabel(label)}
          {shortcut && <span className={styles.hint}>⌘↩</span>}
        </Tooltip.Trigger>
        <Tooltip.Popup className={styles.tooltip} side="top" sideOffset={6}>
          Approve the design — the session finalizes it and the boss starts the work
        </Tooltip.Popup>
      </Tooltip.Root>
      {error && <div role="alert">{error}</div>}
    </div>
  )
}

export function SealedPlan({ finalized }: { finalized: boolean }) {
  return (
    <div role="status" className={styles.card}>
      <svg
        width="14"
        height="14"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <circle cx="12" cy="12" r="10" />
        <path d="m16.24 7.76-2.12 6.36-6.36 2.12 2.12-6.36z" />
      </svg>
      <div className={styles.copy}>
        <span>{finalized ? 'Plan finalized' : 'Handing the design to the boss'}</span>
        <span className={styles.hint}>
          {finalized
            ? 'The design doc is frozen — the boss runs implementation; this session only answers questions.'
            : 'This session no longer takes prompts.'}
        </span>
      </div>
    </div>
  )
}

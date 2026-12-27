import styles from './attention-card.style'
import type { PendingPermission, PendingUserInput, UserInputAnswer } from '@waku/client'
import { TextArea } from 'one/ui'
import { useEffect, useRef, useState } from 'react'
import { createButton } from 'onyxia/pandacss'

const Button = createButton(styles.button)

export type InputDraft = {
  index: number
  selections: Record<string, string[]>
  custom: Record<string, string>
}

export function PermissionCard({
  permission,
  pinned = false,
  onRespond,
}: {
  permission: PendingPermission
  pinned?: boolean
  onRespond: (requestId: string, optionId: string) => Promise<void>
}) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  async function respond(optionId: string) {
    if (busy) return
    setBusy(true)
    setError(null)
    try {
      await onRespond(permission.requestId, optionId)
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not respond.')
      setBusy(false)
    }
  }
  return (
    <div className={pinned ? styles.anchor : styles.permissionLane}>
      <section
        aria-label={permission.title}
        className={styles.permission}
        data-pinned={pinned}
        onKeyDown={(event) => {
          if (event.key !== 'Escape') return
          const deny = permission.options.find((option) => !option.allow)
          if (deny) {
            event.preventDefault()
            event.stopPropagation()
            if (!event.repeat) void respond(deny.id)
          }
        }}
      >
        <div className={styles.permissionTitle}>
          <svg
            width="13"
            height="13"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 20h16a2 2 0 0 0 1.73-2Z" />
            <path d="M12 9v4" />
            <path d="M12 17h.01" />
          </svg>
          {permission.title}
        </div>
        {permission.detail && (
          <div data-request-detail="" className={styles.permissionDetail}>
            {permission.detail}
          </div>
        )}
        <div className={styles.actions}>
          {permission.options.map((option) => (
            <Button
              key={option.id}
              data-choice={option.allow ? 'allow' : 'deny'}
              type="button"
              disabled={busy}
              onClick={() => {
                void respond(option.id)
              }}
            >
              {option.label}
            </Button>
          ))}
        </div>
        {error && <div role="alert">{error}</div>}
      </section>
    </div>
  )
}

export function UserInputCard({
  input,
  onSubmit,
  supportsActions,
  onClarify,
  onDismiss,
  draftKey,
  drafts,
}: {
  input: PendingUserInput
  onSubmit: (requestId: string, answers: UserInputAnswer[]) => Promise<void>
  supportsActions: boolean
  onClarify: (requestId: string, content: string) => Promise<void>
  onDismiss: (requestId: string) => Promise<void>
  draftKey: string
  drafts: Map<string, InputDraft>
}) {
  const [index, setIndex] = useState(() =>
    Math.min(drafts.get(draftKey)?.index ?? 0, Math.max(0, input.questions.length - 1)),
  )
  const [selections, setSelections] = useState<Record<string, string[]>>(
    () => drafts.get(draftKey)?.selections ?? {},
  )
  const [custom, setCustom] = useState<Record<string, string>>(
    () => drafts.get(draftKey)?.custom ?? {},
  )
  const latest = useRef<InputDraft>({ index, selections, custom })
  const settled = useRef(false)
  latest.current = { index, selections, custom }
  useEffect(
    () => () => {
      if (settled.current) return
      drafts.delete(draftKey)
      drafts.set(draftKey, latest.current)
      if (drafts.size > 32) drafts.delete(drafts.keys().next().value!)
    },
    [draftKey, drafts],
  )
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const question = input.questions[index]
  if (!question) return null
  const selected = selections[question.id] ?? []
  const answer = custom[question.id] ?? ''
  const canContinue = Boolean(answer.trim() || selected.length)
  const last = index === input.questions.length - 1
  function select(label: string) {
    setCustom((current) => ({ ...current, [question.id]: '' }))
    setSelections((current) => ({
      ...current,
      [question.id]: question.multiSelect
        ? selected.includes(label)
          ? selected.filter((value) => value !== label)
          : [...selected, label]
        : [label],
    }))
  }
  async function advance() {
    if (!canContinue || busy) return
    if (!last) {
      setIndex(index + 1)
      return
    }
    setBusy(true)
    setError(null)
    try {
      await onSubmit(
        input.requestId,
        input.questions.map((item) => ({
          questionId: item.id,
          answers: custom[item.id]?.trim()
            ? [custom[item.id]!.trim()]
            : (selections[item.id] ?? []),
        })),
      )
      settled.current = true
      drafts.delete(draftKey)
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not send answers.')
      setBusy(false)
    }
  }
  async function act(action: () => Promise<void>) {
    if (busy) return
    setBusy(true)
    setError(null)
    try {
      await action()
      settled.current = true
      drafts.delete(draftKey)
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not respond to the request.')
      setBusy(false)
    }
  }
  return (
    <div className={styles.card}>
      <section className={styles.surface}>
        <div className={styles.questionHeader}>
          {question.header}
          {input.questions.length > 1 && `  ${index + 1} / ${input.questions.length}`}
        </div>
        <div className={styles.question}>{question.question}</div>
        <div className={styles.options} role={question.multiSelect ? 'group' : 'radiogroup'}>
          {question.options.map((option) => (
            <Button
              key={option.label}
              type="button"
              role={question.multiSelect ? 'checkbox' : 'radio'}
              aria-checked={selected.includes(option.label)}
              onClick={() => select(option.label)}
            >
              {option.label}
              {selected.includes(option.label) && (
                <svg
                  width="12"
                  height="12"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  aria-hidden="true"
                >
                  <path d="M20 6 9 17l-5-5" />
                </svg>
              )}
              {option.description && (
                <span className={styles.optionDescription}>{option.description}</span>
              )}
            </Button>
          ))}
        </div>
        <TextArea
          aria-label="Other answer"
          value={answer}
          placeholder="Other…"
          onValueChange={(value) => {
            setCustom((current) => ({ ...current, [question.id]: value }))
            if (value.trim()) setSelections((current) => ({ ...current, [question.id]: [] }))
          }}
          className={styles.answer}
        />
        <div className={styles.actions}>
          {supportsActions && (
            <Button
              type="button"
              disabled={busy}
              onClick={() => {
                void act(() => onDismiss(input.requestId))
              }}
            >
              Dismiss
            </Button>
          )}
          {index > 0 && (
            <Button type="button" onClick={() => setIndex(index - 1)}>
              Back
            </Button>
          )}
          {supportsActions && (
            <Button
              type="button"
              disabled={busy || !answer.trim()}
              onClick={() => {
                void act(() => onClarify(input.requestId, answer))
              }}
            >
              Clarify
            </Button>
          )}
          <Button
            type="button"
            disabled={!canContinue || busy}
            onClick={() => {
              void advance()
            }}
          >
            {last ? 'Submit' : 'Continue'}
          </Button>
        </div>
        {error && <div role="alert">{error}</div>}
      </section>
    </div>
  )
}

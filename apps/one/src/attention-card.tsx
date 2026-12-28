import styles from './attention-card.style'
import type { PendingPermission, PendingUserInput, UserInputAnswer } from '@waku/client'
import { Input } from 'one/ui'
import { DesktopLanguage, desktopText, requestText } from './desktop-language'
import { useContext, useLayoutEffect, useRef, useState } from 'react'
import { createButton } from 'onyxia/pandacss'
import {
  answerEnter,
  inputAnswers,
  questionAnswer,
  finishInputDraft,
  readInputDraft,
  saveInputDraft,
  type InputDraft,
} from './input-draft'

const Button = createButton(styles.button)
const Option = createButton(() => styles.option)
const Action = createButton(() => styles.action)

export function TranscriptTop({
  lifecycle,
  children,
}: {
  lifecycle?: React.ReactNode
  children: React.ReactNode
}) {
  if (!lifecycle && !children) return null
  return (
    <div className={styles.anchor}>
      <div className={styles.strip}>
        {lifecycle}
        {children}
      </div>
    </div>
  )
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
  const locale = useContext(DesktopLanguage)
  const title = requestText(locale, permission.titleI18n, permission.title)
  const detail = requestText(locale, permission.detailI18n, permission.detail)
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
    <div className={pinned ? undefined : styles.permissionLane}>
      <section
        aria-label={title}
        className={styles.permission}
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
          {title}
        </div>
        {detail && (
          <div data-request-detail="" className={styles.permissionDetail}>
            {detail}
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
              {requestText(locale, option.labelI18n, option.label)}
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
  const locale = useContext(DesktopLanguage)
  const [index, setIndex] = useState(() =>
    Math.min(readInputDraft(drafts, draftKey)?.index ?? 0, Math.max(0, input.questions.length - 1)),
  )
  const [selections, setSelections] = useState<Record<string, string[]>>(
    () => readInputDraft(drafts, draftKey)?.selections ?? {},
  )
  const [custom, setCustom] = useState<Record<string, string>>(
    () => readInputDraft(drafts, draftKey)?.custom ?? {},
  )
  const latest = useRef<InputDraft>({ owner: input, index, selections, custom })
  latest.current = { owner: input, index, selections, custom }
  useLayoutEffect(() => {
    drafts.delete(draftKey)
    return () => saveInputDraft(drafts, draftKey, latest.current)
  }, [draftKey, drafts, input])
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const question = input.questions[index]
  if (!question) return null
  const { selected, answer } = questionAnswer(question.id, { custom, selections })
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
      await onSubmit(input.requestId, inputAnswers(input.questions, { custom, selections }))
      finishInputDraft(drafts, draftKey, input)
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
      finishInputDraft(drafts, draftKey, input)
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
          {input.questions.length > 1 && (
            <span className={styles.progress}>
              {desktopText(locale, 'user_input.progress', {
                current: index + 1,
                total: input.questions.length,
              })}
            </span>
          )}
        </div>
        <div className={styles.question}>{question.question}</div>
        {question.options.length > 0 && (
          <div
            className={styles.options}
            role={question.multiSelect ? 'group' : 'radiogroup'}
            aria-label={question.question}
          >
            {question.options.map((option) => (
              <Option
                key={option.label}
                type="button"
                role={question.multiSelect ? 'checkbox' : 'radio'}
                aria-checked={selected.includes(option.label)}
                disabled={busy}
                onClick={() => select(option.label)}
              >
                <span className={styles.optionLabel}>
                  {option.label}
                  {option.description && (
                    <span className={styles.optionDescription}>{option.description}</span>
                  )}
                </span>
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
              </Option>
            ))}
          </div>
        )}
        <div
          className={styles.answerRow}
          data-custom={!!answer.trim()}
          data-options={!!question.options.length}
        >
          <svg
            width="11"
            height="11"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="m15 5 4 4M3 21l5-1L21 7a2.83 2.83 0 0 0-4-4L4 16z" />
          </svg>
          <Input
            aria-label={desktopText(locale, 'a11y.answer')}
            value={answer}
            disabled={busy}
            placeholder={desktopText(locale, 'user_input.other_placeholder')}
            onKeyDown={(event) => {
              const action = answerEnter(
                event,
                event.nativeEvent.isComposing,
                process.env.ONE_PLATFORM === 'macos',
                answer,
              )
              if (!action) return
              event.preventDefault()
              event.stopPropagation()
              if (action === 'advance') void advance()
            }}
            onValueChange={(value) => {
              setCustom((current) => ({ ...current, [question.id]: value }))
              if (value.trim()) setSelections((current) => ({ ...current, [question.id]: [] }))
            }}
            className={styles.answer}
          />
        </div>
        <div className={styles.questionActions}>
          {index > 0 && (
            <Action type="button" disabled={busy} onClick={() => setIndex(index - 1)}>
              {desktopText(locale, 'user_input.back')}
            </Action>
          )}
          {supportsActions && (
            <Action
              type="button"
              disabled={busy}
              onClick={() => void act(() => onDismiss(input.requestId))}
            >
              {desktopText(locale, 'user_input.dismiss')}
            </Action>
          )}
          <span className={styles.spacer} />
          {supportsActions && (
            <Action
              type="button"
              data-action="clarify"
              disabled={busy || !answer.trim()}
              onClick={() => void act(() => onClarify(input.requestId, answer))}
            >
              {desktopText(locale, 'user_input.clarify')}
            </Action>
          )}
          <Action
            type="button"
            data-action="advance"
            disabled={!canContinue || busy}
            onClick={() => void advance()}
          >
            {desktopText(locale, last ? 'user_input.submit' : 'user_input.next')}
          </Action>
        </div>
        {error && <div role="alert">{error}</div>}
      </section>
    </div>
  )
}

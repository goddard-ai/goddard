import type { PendingPermission, PendingUserInput, UserInputAnswer } from '@waku/client'
import { TextArea } from 'one/ui'
import { useState } from 'react'
import { createButton } from 'onyxia/pandacss'
import { css, cva } from '../styled-system/css/index.mjs'

const Button = createButton(
  cva({
    base: {
      minHeight: '28px',
      paddingInline: '13px',
      borderRadius: '9px',
      border: '1px solid var(--hairline)',
      background: 'transparent',
      color: 'var(--text)',
      fontSize: '12.5px',
      cursor: 'default',
      _hover: { background: 'var(--selected)' },
      _focusVisible: { outline: '2px solid var(--accent)' },
    },
  }),
)
const card = css({ width: '100%', maxWidth: '800px', marginInline: 'auto', padding: '0 20px 8px' })
const surface = css({
  padding: '12px',
  borderRadius: '15px',
  border: '1px solid var(--hairline)',
  background: 'var(--raised)',
})
const actions = css({ display: 'flex', gap: '8px', marginTop: '10px', alignItems: 'center' })

export function PermissionCard({
  permission,
  onRespond,
}: {
  permission: PendingPermission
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
    <div className={card}>
      <section
        className={surface}
        onKeyDown={(event) => {
          if (event.key !== 'Escape') return
          const deny = permission.options.find((option) => !option.allow)
          if (deny) {
            event.stopPropagation()
            void respond(deny.id)
          }
        }}
      >
        <div
          className={css({
            display: 'flex',
            gap: '8px',
            alignItems: 'center',
            fontSize: '12.5px',
            fontWeight: '500',
          })}
        >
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
          <div
            className={css({
              marginTop: '8px',
              maxHeight: '92px',
              overflow: 'auto',
              padding: '8px',
              borderRadius: '9px',
              background: 'var(--canvas)',
              color: 'var(--text-secondary)',
              whiteSpace: 'pre-wrap',
              fontFamily: 'monospace',
            })}
          >
            {permission.detail}
          </div>
        )}
        <div className={actions}>
          {permission.options.map((option) => (
            <Button
              key={option.id}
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
}: {
  input: PendingUserInput
  onSubmit: (requestId: string, answers: UserInputAnswer[]) => Promise<void>
}) {
  const [index, setIndex] = useState(0)
  const [selections, setSelections] = useState<Record<string, string[]>>({})
  const [custom, setCustom] = useState<Record<string, string>>({})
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
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not send answers.')
      setBusy(false)
    }
  }
  return (
    <div className={card}>
      <section className={surface}>
        <div className={css({ color: 'var(--text-tertiary)', fontWeight: '600' })}>
          {question.header}
          {input.questions.length > 1 && `  ${index + 1} / ${input.questions.length}`}
        </div>
        <div
          className={css({
            marginTop: '6px',
            fontSize: '13px',
            fontWeight: '500',
            whiteSpace: 'pre-wrap',
          })}
        >
          {question.question}
        </div>
        <div
          className={css({
            display: 'flex',
            flexDirection: 'column',
            gap: '4px',
            marginTop: '9px',
          })}
          role={question.multiSelect ? 'group' : 'radiogroup'}
        >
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
                <span className={css({ display: 'block', color: 'var(--text-secondary)' })}>
                  {option.description}
                </span>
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
          className={css({
            width: '100%',
            minHeight: '34px',
            marginTop: '4px',
            padding: '8px',
            borderRadius: '8px',
            border: '1px solid var(--hairline)',
            background: 'var(--canvas)',
            color: 'var(--text)',
            font: 'inherit',
          })}
        />
        <div className={actions}>
          {index > 0 && (
            <Button type="button" onClick={() => setIndex(index - 1)}>
              Back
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

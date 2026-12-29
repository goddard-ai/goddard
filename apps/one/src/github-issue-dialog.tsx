import { useContext, useLayoutEffect, useRef, useState } from 'react'
import { AlertDialog, Input, TextArea } from 'one/ui'
import { createButton } from 'onyxia/pandacss'
import { DesktopLanguage, desktopText } from './desktop-language'
import { createGithubIssue, issueFields, type CreatedIssue, type IssueForm } from './github-new-issue'
import styles from './github-issue-dialog.style'
import common from './git-commit-dialog.style'

const Create = createButton(() => common.action)

export function GithubIssueDialog({
  form,
  close,
  created,
  notify,
}: {
  form: IssueForm
  close(): void
  created(issue: CreatedIssue): void
  notify(message: string): void
}) {
  const locale = useContext(DesktopLanguage)
  const [fields, setFields] = useState(() => issueFields(form.template))
  const [pending, setPending] = useState(false)
  const [error, setError] = useState('')
  const submitting = useRef(false)
  const active = useRef(true)
  const title = useRef<HTMLInputElement>(null)
  useLayoutEffect(() => {
    active.current = true
    const end = fields.title.length
    title.current?.setSelectionRange(end, end)
    return () => {
      active.current = false
    }
  }, [])
  function dismiss() {
    if (!active.current) return
    active.current = false
    close()
  }
  async function submit() {
    if (submitting.current || !active.current) return
    submitting.current = true
    setPending(true)
    setError('')
    try {
      const issue = await createGithubIssue(form, fields, locale, () => active.current)
      if (!issue) return
      dismiss()
      created(issue)
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : desktopText(locale, 'github.unavailable')
      if (active.current) {
        setPending(false)
        setError(message)
        submitting.current = false
      } else notify(message)
    }
  }
  function field(key: keyof typeof fields) {
    return {
      'aria-label': desktopText(locale, `issue.${key}`),
      placeholder: desktopText(locale, `issue.${key}_placeholder`),
      value: fields[key],
      readOnly: pending,
      onValueChange: (value: string) => setFields((old) => ({ ...old, [key]: value })),
    }
  }
  const icon = <img className={styles.icon} src="/github.svg" alt="" />
  return (
    <AlertDialog.Root
      open
      onOpenChange={(open) => {
        if (!open) dismiss()
      }}
    >
      <AlertDialog.Viewport>
        <AlertDialog.Backdrop className={common.scrim} onClick={dismiss} />
        <AlertDialog.Popup
          className={styles.card}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing) return
            if (event.key === 'Escape') dismiss()
            else if (
              event.key === 'Enter' &&
              event.metaKey &&
              !event.shiftKey &&
              !event.ctrlKey &&
              !event.altKey
            ) {
              if (!event.repeat) void submit()
            } else return
            event.preventDefault()
            event.stopPropagation()
          }}
        >
          <AlertDialog.Title className={common.header}>
            {icon}
            {desktopText(locale, 'issue.new')}
            <span className={styles.repo}>
              {form.repo.owner}/{form.repo.name}
            </span>
          </AlertDialog.Title>
          <div className={common.separator} />
          <Input autoFocus ref={title} className={styles.title} {...field('title')} />
          <div className={common.separator} />
          <TextArea className={styles.body} {...field('body')} />
          {(['labels', 'assignees', 'milestone'] as const).map((key) => (
            <div key={key}>
              <div className={common.separator} />
              <label className={styles.row}>
                <span className={styles.caption}>{desktopText(locale, `issue.${key}`)}</span>
                <Input className={styles.field} {...field(key)} />
              </label>
            </div>
          ))}
          {error && (
            <div role="alert" className={common.error}>
              {error}
            </div>
          )}
          <div className={common.separator} />
          <div className={common.actions}>
            <Create disabled={pending} aria-busy={pending} onClick={() => void submit()}>
              {pending ? (
                <svg
                  className={styles.spinner}
                  width="15"
                  height="15"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                  aria-hidden="true"
                >
                  <path d="M21 12a9 9 0 1 1-9-9" />
                </svg>
              ) : (
                icon
              )}
              <span className={common.label}>
                {desktopText(locale, pending ? 'issue.creating' : 'issue.create')}
              </span>
              <kbd>⌘↩</kbd>
            </Create>
          </div>
        </AlertDialog.Popup>
      </AlertDialog.Viewport>
    </AlertDialog.Root>
  )
}

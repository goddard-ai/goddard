import type { jevTabLink } from './jev-settings'
import { SettingTitle } from './setting-title'
import { Fragment, useContext, useState } from 'react'
import { createButton } from 'onyxia/pandacss'
import { Input, TextArea } from 'one/ui'
import { browserComposerPreferenceStorage } from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import { suggestedPrompts, type promptRows, type PromptText } from './suggested-prompts'
import page from './jev-settings-page.style'
import shared from './daemon-settings-page.style'
import styles from './suggested-prompt-settings.style'

type Row = ReturnType<typeof promptRows>[number]
const Button = createButton(() => page.button)
export function SuggestedPromptSettings({
  rows,
  visible,
  link,
}: {
  rows: Row[]
  visible: boolean
  link: ReturnType<typeof jevTabLink>
}) {
  const locale = useContext(DesktopLanguage)
  const [edit, setEdit] = useState<{ id: Row['id']; value: PromptText }>()
  const [error, setError] = useState<{ id: Row['id']; message: string }>()
  function persist(id: Row['id'], value: PromptText | null) {
    const message = suggestedPrompts.save(locale, id, value, browserComposerPreferenceStorage())
    setError(message ? { id, message } : undefined)
    if (!message && edit?.id === id) setEdit(undefined)
  }
  if (!visible || !rows.length) return null
  return (
    <>
      <h2 className={shared.groupTitle}>{desktopText(locale, 'jev.group_prompts')}</h2>
      {rows.map(({ id, title, description, custom, value }) => {
        const workflow = id === 'approve-plan' || id === 'fix-ci' || id === 'address-review'
        const draft = edit?.id === id ? edit.value : null
        function update(patch: Partial<PromptText>) {
          if (draft) setEdit({ id, value: { ...draft, ...patch } })
        }
        return (
          <Fragment key={id}>
            <div className={page.card}>
              <div className={page.row}>
                <img className={styles.icon} src="/sparkle.svg" alt="" />
                <div className={shared.info}>
                  <h3 className={shared.label}>
                    <SettingTitle {...link('prompt/' + id)}>{title}</SettingTitle>
                  </h3>
                  <div className={shared.description}>{description}</div>
                </div>
                <div className={styles.controls} role="group" aria-label={title}>
                  <Button
                    type="button"
                    onClick={() => {
                      setEdit({ id, value })
                      setError(undefined)
                    }}
                  >
                    {desktopText(locale, 'suggestions.edit_prompt')}
                  </Button>
                  <Button type="button" disabled={!custom} onClick={() => persist(id, null)}>
                    {desktopText(locale, 'suggestions.reset_prompt')}
                  </Button>
                </div>
              </div>
            </div>
            {draft && (
              <div className={styles.form}>
                <h3 className={shared.label}>{desktopText(locale, 'suggestions.edit_prompt')}</h3>
                <div className={styles.help}>
                  {desktopText(locale, 'suggestions.prompt_editor_description')}
                </div>
                <label className={styles.field}>
                  {desktopText(locale, 'suggestions.label')}
                  <span className={styles.help}>
                    {desktopText(locale, 'suggestions.label_help')}
                  </span>
                  <Input
                    className={styles.input}
                    autoFocus
                    value={draft.label}
                    onValueChange={(label) => update({ label })}
                  />
                </label>
                <label className={styles.field}>
                  {desktopText(locale, 'suggestions.prompt_text')}
                  <span className={styles.help}>
                    {desktopText(locale, 'suggestions.prompt_help')}
                  </span>
                  <TextArea
                    className={styles.input}
                    value={draft.prompt}
                    onValueChange={(prompt) => update({ prompt })}
                  />
                </label>
                <label className={styles.field}>
                  {desktopText(locale, 'suggestions.condition')}
                  <span className={styles.help}>
                    {desktopText(
                      locale,
                      workflow
                        ? 'suggestions.workflow_condition_help'
                        : 'suggestions.condition_help',
                    )}
                  </span>
                  <TextArea
                    className={styles.input}
                    value={draft.condition}
                    onValueChange={(condition) => update({ condition })}
                  />
                </label>
                <div className={styles.controls}>
                  <Button
                    type="button"
                    onClick={() => {
                      setError(undefined)
                      setEdit(undefined)
                    }}
                  >
                    {desktopText(locale, 'commands.cancel')}
                  </Button>
                  <Button type="button" onClick={() => persist(id, draft)}>
                    {desktopText(locale, 'commands.save')}
                  </Button>
                </div>
              </div>
            )}
            {error?.id === id && <div role="alert">{error.message}</div>}
          </Fragment>
        )
      })}
    </>
  )
}

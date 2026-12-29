import { SettingTitle } from './setting-title'
import { useState, useEffect, useContext, useRef } from 'react'
import { Input, TextArea } from 'one/ui'
import { Slider } from 'onyxia/controls'
import { createButton } from 'onyxia/pandacss'
import type { AutoPromptRule, WakuClient } from '@waku/client'
import { DesktopLanguage, desktopText } from './desktop-language'
import { Zap } from './zap-icon'
import type { JevEdit, jevTabLink } from './jev-settings'
import {
  newQuestion,
  collectPrompt,
  completePrompt,
  promptDraft,
  readyRule,
  previewPrompt,
} from './auto-prompt-rules'
import styles from './jev-tabs.style'
import page from './jev-settings-page.style'
import shared from './daemon-settings-page.style'
import slider from './notification-settings-group.style'

const Button = createButton(() => page.button)
export type PromptProps = {
  client: WakuClient
  previewTaskId?: string
  pending: boolean
  change: (edit: JevEdit) => Promise<boolean | undefined>
}
type Draft = ReturnType<typeof promptDraft>
export function AutoPrompts({
  client,
  previewTaskId,
  pending,
  change,
  rules,
  link,
  visible,
}: PromptProps & {
  visible: boolean
  rules: AutoPromptRule[]
  link: ReturnType<typeof jevTabLink>
}) {
  const locale = useContext(DesktopLanguage)
  const [draft, setDraft] = useState<Draft>()
  const [advanced, setAdvanced] = useState(false)
  const [status, setStatus] = useState('')
  const [working, setWorking] = useState(false)
  const [preview, setPreview] = useState<Awaited<ReturnType<typeof previewPrompt>>>()
  const generation = useRef(0)
  const previewOwner = useRef(previewTaskId)
  useEffect(() => {
    setDraft(undefined)
    setWorking(false)
    return () => {
      generation.current++
    }
  }, [client])
  useEffect(() => {
    setPreview(undefined)
    previewOwner.current = previewTaskId
  }, [previewTaskId])
  const busy = pending || working
  function edit(next?: Draft) {
    generation.current++
    setDraft(next)
    setStatus('')
    setPreview(undefined)
  }
  function open(rule?: AutoPromptRule) {
    setAdvanced(false)
    edit(promptDraft(rule))
  }
  function update(patch: Partial<Draft>) {
    if (draft && !busy) edit({ ...draft, ...patch })
  }
  async function run(action: 'save' | 'suggest' | 'preview') {
    if (!draft || busy) return
    const request = ++generation.current
    const current = () =>
      request === generation.current &&
      (action !== 'preview' || previewOwner.current === previewTaskId)
    setWorking(true)
    setStatus('')
    setPreview(undefined)
    try {
      const rule = collectPrompt(locale, draft)
      if (action === 'preview') {
        const result = await previewPrompt(client, locale, rule, previewTaskId, current)
        if (current()) setPreview(result)
        return
      }
      if (action === 'suggest' && readyRule(rule)) {
        setStatus(desktopText(locale, 'auto_prompts.values_complete'))
        return
      }
      const completed = await completePrompt(client, locale, rule)
      if (!current()) return
      if (!readyRule(rule)) setAdvanced(true)
      if (action === 'suggest') {
        setDraft({ ...promptDraft(completed), before: draft.before })
        setStatus(desktopText(locale, 'auto_prompts.suggested'))
      } else if (
        (await change({ promptRule: { before: draft.before, save: completed } })) &&
        current()
      ) {
        setDraft(promptDraft(completed))
        setStatus(desktopText(locale, 'auto_prompts.saved_disabled'))
      }
    } catch (error) {
      if (current())
        setStatus(
          error instanceof Error
            ? error.message
            : desktopText(locale, 'auto_prompts.preview_incomplete'),
        )
    } finally {
      if (request === generation.current) setWorking(false)
    }
  }
  if (!visible) return null
  const raw = Number(draft?.threshold)
  const percent = draft?.threshold.trim() && raw >= 0 && raw <= 1 ? Math.round(raw * 100) : 85
  const sensitivity = desktopText(locale, 'auto_prompts.sensitivity')
  const setPercent = (v: number) => update({ threshold: (v / 100).toFixed(2) })
  return (
    <>
      <h2 className={shared.groupTitle}>{desktopText(locale, 'jev.group_prompts')}</h2>
      <div className={page.card}>
        {!rules.length && (
          <div className={page.row}>
            <Zap />
            <div className={shared.info}>
              <h3 className={shared.label}>
                <SettingTitle {...link('empty')}>
                  {desktopText(locale, 'auto_prompts.title')}
                </SettingTitle>
              </h3>
              <div className={shared.description}>
                {desktopText(locale, 'auto_prompts.description')}
              </div>
            </div>
          </div>
        )}
        {rules.map((rule) => (
          <div className={page.row} key={rule.id}>
            <Zap />
            <div className={shared.info}>
              <h3 className={shared.label}>
                <SettingTitle {...link('prompt/' + rule.id)}>{rule.name}</SettingTitle>
              </h3>
              <div className={shared.description}>{rule.prompt}</div>
            </div>
            <div className={styles.controls} role="group" aria-label={rule.name}>
              <Button type="button" disabled={busy} onClick={() => open(rule)}>
                {desktopText(locale, 'auto_prompts.edit')}
              </Button>
              <Button
                type="button"
                disabled={busy || (!rule.enabled && !readyRule(rule))}
                onClick={async () => {
                  if (
                    (await change({ promptRule: { before: rule, action: 'toggle' } })) &&
                    draft?.id === rule.id
                  )
                    edit()
                }}
              >
                {desktopText(locale, rule.enabled ? 'auto_prompts.disable' : 'auto_prompts.enable')}
              </Button>
              <Button
                type="button"
                disabled={busy}
                onClick={async () => {
                  if (
                    (await change({ promptRule: { before: rule, action: 'remove' } })) &&
                    draft?.id === rule.id
                  )
                    edit()
                }}
              >
                {desktopText(locale, 'auto_prompts.remove')}
              </Button>
            </div>
          </div>
        ))}
        <div className={page.footer}>
          <Button type="button" disabled={busy} onClick={() => open()}>
            {desktopText(locale, 'auto_prompts.add')}
          </Button>
        </div>
      </div>
      {draft && (
        <div className={styles.editor}>
          <label className={styles.field}>
            {desktopText(locale, 'auto_prompts.name')}
            <span className={shared.description}>
              {desktopText(locale, 'auto_prompts.name_description')}
            </span>
            <Input
              autoFocus
              readOnly={busy}
              placeholder={desktopText(locale, 'auto_prompts.name_placeholder')}
              value={draft.name}
              onValueChange={(name) => update({ name })}
            />
          </label>
          <label className={styles.field}>
            {desktopText(locale, 'auto_prompts.prompt')}
            <span className={shared.description}>
              {desktopText(locale, 'auto_prompts.prompt_description')}
            </span>
            <TextArea
              className={styles.multiline}
              readOnly={busy}
              placeholder={desktopText(locale, 'auto_prompts.prompt_placeholder')}
              value={draft.prompt}
              onValueChange={(prompt) => update({ prompt })}
            />
          </label>
          {draft.questions.map((q, index) => {
            const patch = (props: Partial<typeof q>) =>
              update({
                questions: draft.questions.map((item) =>
                  item.id === q.id ? { ...item, ...props } : item,
                ),
              })
            return (
              <div className={styles.field} key={q.id}>
                <div className={styles.controls}>
                  <h3 className={shared.label}>
                    {desktopText(locale, 'auto_prompts.question', { number: index + 1 })}
                  </h3>
                  {draft.questions.length > 1 && (
                    <Button
                      type="button"
                      disabled={busy}
                      onClick={() =>
                        update({ questions: draft.questions.filter((item) => item.id !== q.id) })
                      }
                    >
                      {desktopText(locale, 'auto_prompts.remove')}
                    </Button>
                  )}
                </div>
                <label className={styles.field}>
                  {desktopText(locale, 'auto_prompts.question_label')}
                  <span className={shared.description}>
                    {desktopText(locale, 'auto_prompts.question_description')}
                  </span>
                  <TextArea
                    className={styles.multiline}
                    readOnly={busy}
                    placeholder={desktopText(locale, 'auto_prompts.question_placeholder')}
                    value={q.instructions}
                    onValueChange={(instructions) => patch({ instructions })}
                  />
                </label>
                {advanced && (
                  <label className={styles.field}>
                    {desktopText(locale, 'auto_prompts.weight')}
                    <Input
                      readOnly={busy}
                      value={q.weight}
                      onValueChange={(weight) => patch({ weight })}
                    />
                  </label>
                )}
              </div>
            )
          })}
          <h3 className={shared.label}>{sensitivity}</h3>
          <div className={shared.description}>
            {desktopText(locale, 'auto_prompts.sensitivity_description')}
          </div>
          <div className={styles.controls}>
            <span className={styles.detail}>{desktopText(locale, 'auto_prompts.more_often')}</span>
            <div
              className={slider.volume}
              onKeyDownCapture={(event) => {
                if (busy || event.altKey || event.ctrlKey || event.metaKey) return
                const v = (
                  {
                    ArrowUp: percent + 1,
                    ArrowRight: percent + 1,
                    ArrowDown: percent - 1,
                    ArrowLeft: percent - 1,
                    Home: 0,
                    End: 100,
                  } as Record<string, number>
                )[event.key]
                if (typeof v !== 'number') return
                event.preventDefault()
                event.stopPropagation()
                setPercent(Math.min(100, Math.max(0, v)))
              }}
            >
              <Slider<number>
                aria-label={sensitivity}
                disabled={busy}
                min={0}
                max={100}
                step={1}
                showValue={false}
                format={(v) => v + '%'}
                classNames={{
                  control: slider.control,
                  track: slider.track,
                  fill: slider.fill,
                  thumb: slider.thumb,
                }}
                value={percent}
                onValueChange={setPercent}
              />
            </div>
            <span className={styles.detail}>{desktopText(locale, 'auto_prompts.less_often')}</span>
            <span className={styles.value}>{percent}%</span>
          </div>
          {advanced && (
            <label className={styles.field}>
              {desktopText(locale, 'auto_prompts.threshold')}
              <span className={shared.description}>
                {desktopText(locale, 'auto_prompts.threshold_description')}
              </span>
              <Input
                readOnly={busy}
                placeholder="0.80"
                value={draft.threshold}
                onValueChange={(threshold) => update({ threshold })}
              />
            </label>
          )}
          <div className={styles.controls}>
            <Button
              type="button"
              disabled={busy}
              onClick={() => update({ questions: [...draft.questions, newQuestion()] })}
            >
              {desktopText(locale, 'auto_prompts.add_question')}
            </Button>
            <Button
              type="button"
              disabled={busy}
              aria-expanded={advanced}
              onClick={() => setAdvanced(!advanced)}
            >
              {desktopText(locale, 'auto_prompts.advanced')}
            </Button>
            <Button type="button" disabled={busy} onClick={() => void run('suggest')}>
              {desktopText(locale, 'auto_prompts.suggest')}
            </Button>
            <Button type="button" disabled={busy} onClick={() => void run('preview')}>
              {desktopText(locale, 'auto_prompts.try_task')}
            </Button>
            <Button type="button" disabled={busy} onClick={() => void run('save')}>
              {desktopText(locale, 'auto_prompts.save')}
            </Button>
            <Button type="button" disabled={busy} onClick={() => edit()}>
              {desktopText(locale, 'common.cancel')}
            </Button>
          </div>
          {(working || status) && (
            <div role="status">
              {working ? desktopText(locale, 'auto_prompts.working') : status}
            </div>
          )}
          {preview && (
            <div role="status">
              {preview.answers.map((answer) => (
                <div key={answer.id}>
                  {answer.label} {Math.round(answer.value * 100)}%
                </div>
              ))}
              {desktopText(
                locale,
                preview.send ? 'auto_prompts.would_send' : 'auto_prompts.would_skip',
              )}{' '}
              {Math.round(preview.score * 100)}%
            </div>
          )}
        </div>
      )}
    </>
  )
}

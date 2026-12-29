import { jevTabLink, jevTabs as tabs } from './jev-settings'
import { SettingTitle } from './setting-title'
import { useContext, useEffect, useState } from 'react'
import { createButton } from 'onyxia/pandacss'
import { useSnapshot } from 'onyxia/valtio'
import {
  browserComposerPreferenceStorage,
  type AutoPromptRule,
  type EvalUsageStats,
  type WakuClient,
} from '@waku/client'
import { DesktopLanguage, desktopText, type DesktopLocale } from './desktop-language'
import { matchesJev, usageRows } from './jev-usage'
import { automaticActions, suggestions, suggestionRows, actions } from './suggestion-settings'
import { clearStatusMarkers } from './status-store'
import { promptRows } from './suggested-prompts'
import { SuggestedPromptSettings } from './suggested-prompt-settings'
import { AutoPrompts, type PromptProps } from './auto-prompts'
import { Zap } from './zap-icon'
import styles from './jev-tabs.style'
import shared from './daemon-settings-page.style'
import page from './jev-settings-page.style'

const Tab = createButton(() => styles.tab)
const Button = createButton(() => page.button)
export function useJevUsage(client?: WakuClient | null) {
  const [result, setResult] = useState<{ client: WakuClient; stats: EvalUsageStats }>()
  useEffect(() => {
    let live = true
    setResult(undefined)
    if (client)
      void client
        .request({ type: 'loadEvalUsage' })
        .then((reply) => {
          if (live && reply.type === 'evalUsage') setResult({ client, stats: reply.stats })
        })
        .catch(() => {})
    return () => {
      live = false
    }
  }, [client])
  return result && result.client === client ? result.stats : undefined
}
export function jevSections(
  locale: DesktopLocale,
  query: string,
  stats?: EvalUsageStats,
  rules: AutoPromptRule[] = [],
  overrides: Parameters<typeof promptRows>[1] = {},
  disabled: readonly string[] = [],
) {
  const automatic = automaticActions
    .filter((id) => !disabled.includes(id))
    .map((id) => {
      const key = actions.find((entry) => entry[0] === id)?.[1] ?? 'suggestions.do_that'
      return { id, title: desktopText(locale, key) }
    })
    .filter((row) =>
      matchesJev(
        query,
        desktopText(locale, 'jev.tab_automation'),
        desktopText(locale, 'jev.group_suggested_actions'),
        row.title,
        desktopText(locale, 'suggestions.automatic_action_description'),
      ),
    )
  const markers = matchesJev(
    query,
    desktopText(locale, 'jev.status_markers_title'),
    desktopText(locale, 'jev.status_markers_description'),
  )
  const fast = matchesJev(
    query,
    desktopText(locale, 'jev.tab_suggestions'),
    desktopText(locale, 'suggestions.move_fast_title'),
    desktopText(locale, 'suggestions.move_fast_description'),
  )
  const canned = promptRows(locale, overrides).filter((row) =>
    matchesJev(
      query,
      desktopText(locale, 'jev.tab_suggestions'),
      desktopText(locale, 'jev.group_prompts'),
      row.title,
      row.description,
    ),
  )
  const usage = usageRows(locale, stats, query)
  const group = desktopText(locale, 'jev.group_actions')
  const master = matchesJev(
    query,
    desktopText(locale, 'jev.suggested_actions_title'),
    desktopText(locale, 'jev.suggested_actions_description'),
  )
  const ids = suggestionRows(locale, [])
    .filter((row) =>
      matchesJev(
        query,
        desktopText(locale, 'jev.tab_suggestions'),
        group,
        desktopText(locale, 'suggestions.actions_description'),
        row.title,
        row.description,
      ),
    )
    .map((row) => row.id)
  const matches = (name: string, prompt: string) =>
    matchesJev(
      query,
      desktopText(locale, 'jev.tab_automation'),
      desktopText(locale, 'jev.group_prompts'),
      desktopText(locale, 'auto_prompts.title'),
      name,
      prompt,
    )
  const prompts = rules.filter((rule) => matches(rule.name, rule.prompt))
  const automation =
    prompts.length > 0 ||
    (!rules.length &&
      matches(
        desktopText(locale, 'auto_prompts.title'),
        desktopText(locale, 'auto_prompts.description'),
      ))
  return {
    usage,
    master,
    markers,
    ids,
    group,
    prompts,
    automation,
    canned,
    fast,
    automatic,
    visible:
      !!automatic.length ||
      markers ||
      fast ||
      !!canned.length ||
      master ||
      !!ids.length ||
      automation ||
      !!usage.length,
  }
}
export function JevTabs({
  sections,
  searching,
  ...props
}: PromptProps & { sections: ReturnType<typeof jevSections>; searching: boolean }) {
  const locale = useContext(DesktopLanguage)
  const [tab, setTab] = useState<(typeof tabs)[number]>('suggestions')
  const suggestion = jevTabLink(setTab, 'suggestions')
  const automation = jevTabLink(setTab, 'automation')
  const usage = jevTabLink(setTab, 'usage')
  const choices = useSnapshot(suggestions.state)
  const [failed, setFailed] = useState(false)
  const toggle = (id?: (typeof actions)[number][0] | 'fast' | 'markers') => {
    const saved = suggestions.toggle(browserComposerPreferenceStorage(), id)
    if (saved && id === 'markers' && !suggestions.state.markers) clearStatusMarkers()
    setFailed(!saved)
  }
  const count = ['do-that', ...actions.map(([id]) => id)]
  const total = count.length
  const enabled = count.filter((id) => !choices.disabled.includes(id)).length
  return (
    <>
      {sections.markers && (
        <div className={page.card}>
          <div className={page.row}>
            <svg
              aria-hidden="true"
              width="16"
              height="16"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
            >
              <circle cx="12" cy="12" r="10" />
              <circle cx="12" cy="12" r="3" />
            </svg>
            <div className={shared.info}>
              <h2 className={shared.label}>
                <SettingTitle>{desktopText(locale, 'jev.status_markers_title')}</SettingTitle>
              </h2>
              <div className={shared.description}>
                {desktopText(locale, 'jev.status_markers_description')}
              </div>
            </div>
            <Button type="button" aria-pressed={choices.markers} onClick={() => toggle('markers')}>
              {desktopText(
                locale,
                choices.markers ? 'auto_prompts.disable' : 'auto_prompts.enable',
              )}
            </Button>
          </div>
        </div>
      )}
      {sections.master && (
        <div className={page.card}>
          <div className={page.row}>
            <Zap />
            <div className={shared.info}>
              <h2 className={shared.label}>
                <SettingTitle>{desktopText(locale, 'jev.suggested_actions_title')}</SettingTitle>
              </h2>
              <div className={shared.description}>
                {desktopText(locale, 'jev.suggested_actions_description')}
              </div>
            </div>
            <Button type="button" aria-pressed={choices.enabled} onClick={() => toggle()}>
              {desktopText(
                locale,
                choices.enabled ? 'auto_prompts.disable' : 'auto_prompts.enable',
              )}
            </Button>
          </div>
        </div>
      )}
      {failed && <div role="alert">Could not save suggestion preferences.</div>}
      {!searching && (
        <div className={styles.strip}>
          {tabs.map((id) => (
            <Tab key={id} type="button" aria-pressed={tab === id} onClick={() => setTab(id)}>
              {desktopText(locale, `jev.tab_${id}`)}
            </Tab>
          ))}
        </div>
      )}
      {(searching || tab === 'suggestions') && sections.fast && (
        <div className={page.card}>
          <div className={page.row}>
            <svg
              aria-hidden="true"
              width="16"
              height="16"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
            >
              <path d="m12 14 4-4M3.34 19a10 10 0 1 1 17.32 0" />
            </svg>
            <div className={shared.info}>
              <h3 className={shared.label}>
                <SettingTitle {...suggestion('fast')}>
                  {desktopText(locale, 'suggestions.move_fast_title')}
                </SettingTitle>
              </h3>
              <div className={shared.description}>
                {desktopText(locale, 'suggestions.move_fast_description')}
              </div>
            </div>
            <Button
              type="button"
              disabled={!choices.enabled}
              aria-pressed={choices.fast}
              onClick={() => toggle('fast')}
            >
              {desktopText(locale, choices.fast ? 'auto_prompts.disable' : 'auto_prompts.enable')}
            </Button>
          </div>
        </div>
      )}
      <SuggestedPromptSettings
        link={suggestion}
        visible={searching || tab === 'suggestions'}
        rows={sections.canned}
      />
      {(searching || tab === 'suggestions') && sections.ids.length > 0 && (
        <>
          <h2 className={shared.groupTitle}>{sections.group}</h2>
          <div className={page.card}>
            <div className={page.row}>
              <Zap />
              <div className={shared.info}>
                <h3 className={shared.label}>
                  <SettingTitle {...suggestion('count')}>
                    {desktopText(locale, 'suggestions.actions_enabled_count', { enabled, total })}
                  </SettingTitle>
                </h3>
                <div className={shared.description}>
                  {desktopText(locale, 'suggestions.actions_description')}
                </div>
              </div>
            </div>
            {suggestionRows(locale, choices.disabled)
              .filter((row) => sections.ids.includes(row.id))
              .map((row) => (
                <div key={row.id} className={page.row}>
                  <Zap />
                  <div className={shared.info}>
                    <h3 className={row.enabled ? shared.label : styles.value}>
                      <SettingTitle {...suggestion('action/' + row.id)}>{row.title}</SettingTitle>
                    </h3>
                    <div className={shared.description}>{row.description}</div>
                  </div>
                  <span className={styles.value}>
                    {desktopText(
                      locale,
                      row.enabled ? 'suggestions.action_on' : 'suggestions.action_off',
                    )}
                  </span>
                  <button
                    type="button"
                    role="switch"
                    aria-label={row.title}
                    aria-checked={row.enabled}
                    className={row.enabled ? shared.on : shared.off}
                    onClick={() => toggle(row.id)}
                  >
                    <span className={shared.thumb} />
                  </button>
                </div>
              ))}
          </div>
        </>
      )}
      <AutoPrompts
        link={automation}
        {...props}
        visible={(searching || tab === 'automation') && sections.automation}
        rules={sections.prompts}
      />
      {(searching || tab === 'automation') && (!searching || sections.automatic.length > 0) && (
        <>
          <h2 className={shared.groupTitle}>
            {desktopText(locale, 'jev.group_suggested_actions')}
          </h2>
          <div className={page.card}>
            {!sections.automatic.length && (
              <div className={page.row}>{desktopText(locale, 'jev.no_enabled_actions')}</div>
            )}
            {sections.automatic.map(({ id, title }) => {
              const threshold = choices.automatic[id]
              const update = (value: number | null) =>
                setFailed(!suggestions.setAutomatic(browserComposerPreferenceStorage(), id, value))
              return (
                <div key={id} className={page.row}>
                  <Zap />
                  <div className={shared.info}>
                    <h3 className={shared.label}>
                      <SettingTitle {...automation('action/' + id)}>{title}</SettingTitle>
                    </h3>
                    <div className={shared.description}>
                      {desktopText(locale, 'suggestions.automatic_action_description')}
                    </div>
                  </div>
                  <div className={styles.controls} role="group" aria-label={title}>
                    <Button
                      type="button"
                      aria-pressed={threshold !== undefined}
                      onClick={() => update(threshold === undefined ? 95 : null)}
                    >
                      {desktopText(
                        locale,
                        threshold === undefined ? 'auto_prompts.enable' : 'auto_prompts.disable',
                      )}
                    </Button>
                    <Button
                      type="button"
                      aria-label={`Decrease threshold for ${title}`}
                      disabled={threshold === undefined || threshold <= 80}
                      onClick={() => update((threshold ?? 95) - 1)}
                    >
                      <svg
                        aria-hidden="true"
                        width="12"
                        height="12"
                        viewBox="0 0 24 24"
                        stroke="currentColor"
                        strokeWidth="2"
                        strokeLinecap="round"
                      >
                        <path d="M5 12h14" />
                      </svg>
                    </Button>
                    <span aria-live="polite" className={styles.value}>
                      {threshold ?? 95}%
                    </span>
                    <Button
                      type="button"
                      aria-label={`Increase threshold for ${title}`}
                      disabled={threshold === undefined || threshold >= 100}
                      onClick={() => update((threshold ?? 95) + 1)}
                    >
                      <svg
                        aria-hidden="true"
                        width="12"
                        height="12"
                        viewBox="0 0 24 24"
                        stroke="currentColor"
                        strokeWidth="2"
                        strokeLinecap="round"
                      >
                        <path d="M5 12h14M12 5v14" />
                      </svg>
                    </Button>
                  </div>
                </div>
              )
            })}
          </div>
        </>
      )}
      {(searching || tab === 'usage') && !!sections.usage.length && (
        <div className={page.card}>
          {sections.usage.map((row) => (
            <div key={row.key} className={styles.row}>
              <svg
                aria-hidden="true"
                width="16"
                height="16"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                strokeLinejoin="round"
              >
                <path d="M3 3v18h18M9 17V9M13 17V5M17 17v-3" />
              </svg>
              <div className={shared.info}>
                <h3 className={shared.label}>
                  <SettingTitle {...usage(row.key)}>{row.title}</SettingTitle>
                </h3>
                <div className={shared.description}>{row.description}</div>
              </div>
              {row.calls && <span className={styles.detail}>{row.calls}</span>}
              <span className={styles.value}>{row.tokens}</span>
            </div>
          ))}
        </div>
      )}
    </>
  )
}

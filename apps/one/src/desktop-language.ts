import { createContext } from 'react'
import type { WireTranslation } from '@waku/client'
import messages from './desktop-messages.json'

export type DesktopLocale = 'en' | 'ja' | 'zh-CN'
export const DesktopLanguage = createContext<DesktopLocale>('en')

// Match AppLanguage's persisted names and the first preferred system language.
export function desktopLocale(language: unknown, preferred = ''): DesktopLocale {
  if (language === 'english') return 'en'
  if (language === 'japanese') return 'ja'
  if (language === 'simplified-chinese') return 'zh-CN'
  const id = preferred.replaceAll('_', '-').toLowerCase()
  if (id === 'ja' || id.startsWith('ja-')) return 'ja'
  if (id === 'zh-cn' || id === 'zh-sg' || id.startsWith('zh-hans')) return 'zh-CN'
  return 'en'
}

type Params = Record<string, string | number>
type Key = keyof typeof messages

// Rename templates use {name}, while the other catalog entries use %{name}.
// Never interpret an inserted command, title or path as another template.
function format(template: string, params: Params, fallback: string) {
  let missing = false
  const text = template.replace(/%?\{(\w+)\}/g, (_, name: string) => {
    if (!Object.hasOwn(params, name)) missing = true
    return String(params[name])
  })
  return missing ? fallback : text
}

export function desktopText(locale: DesktopLocale, key: Key, params: Params = {}) {
  return format(messages[key][locale], params, messages[key].en)
}

export type FindResult = { current: number | null; total: number; limited: boolean }

// The terminal worker, file scan and transcript pages all use zero-based indexes.
export function findStatus(locale: DesktopLocale, query: string, result?: FindResult) {
  if (!query) return ''
  if (!result) return desktopText(locale, 'find.searching')
  if (!result.total || result.current === null) return desktopText(locale, 'find.no_results')
  return desktopText(locale, 'find.result_count', {
    current: result.current + 1,
    total: String(result.total) + (result.limited ? '+' : ''),
  })
}

export function requestText(
  locale: DesktopLocale,
  wire: WireTranslation | undefined,
  fallback: string,
) {
  if (!wire || !Object.hasOwn(messages, wire.key)) return fallback
  return format(messages[wire.key as Key][locale], wire.args ?? {}, fallback)
}

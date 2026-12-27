import { desktopText, type DesktopLocale } from './desktop-language'

type Operation = 'rebase' | 'merge'
type Source = { landing: string } | { destination: string } | undefined

export function conflictPrompt(locale: DesktopLocale, operation: Operation, source?: Source) {
  const merge = operation === 'merge'
  if (!source)
    return desktopText(
      locale,
      merge ? 'git_panel.resolve_merge_prompt' : 'git_panel.resolve_rebase_prompt',
    )
  if ('landing' in source)
    return desktopText(
      locale,
      merge ? 'git_panel.resolve_land_merge_prompt' : 'git_panel.resolve_land_rebase_prompt',
      { base: source.landing },
    )
  return desktopText(
    locale,
    merge ? 'git_panel.resolve_merge_onto_prompt' : 'git_panel.resolve_rebase_onto_prompt',
    { base: source.destination },
  )
}

export function conflictDescription(locale: DesktopLocale, source?: Source) {
  if (!source) return desktopText(locale, 'git_panel.conflict_description')
  if ('landing' in source)
    return desktopText(locale, 'git_panel.land_conflict_description', { base: source.landing })
  return desktopText(locale, 'git_panel.rebase_onto_conflict_description', {
    base: source.destination,
  })
}

export function abortLabel(locale: DesktopLocale, operation: Operation) {
  return desktopText(
    locale,
    operation === 'rebase' ? 'git_panel.abort_rebase' : 'git_panel.abort_merge',
  )
}

// One can resume a partial base metadata save after the Git operation has stopped.
export const retryBaseDraft = {
  en: 'Resolve in chat again to finish saving the base branch and preparing the draft.',
  ja: '「チャットで解決」をもう一度選択して、ベースブランチの保存と下書きの準備を完了してください。',
  'zh-CN': '再次选择“在对话中解决”，以完成基准分支的保存和草稿的准备。',
}

export function conflictSummary(
  locale: DesktopLocale,
  conflict: { in_progress: Operation; files: readonly string[] },
) {
  const title = desktopText(
    locale,
    conflict.in_progress === 'rebase' ? 'git_panel.rebase_conflict' : 'git_panel.merge_conflict',
  )
  return conflict.files.length ? title + ' · ' + conflict.files.join(', ') : title
}

import { landingStatusText, type LandingView, type LandTarget } from '@waku/client'
import { desktopText, requestText, type DesktopLocale } from './desktop-language'

export function landingConfirmation(locale: DesktopLocale, { branch: base, ahead }: LandTarget) {
  return {
    title: desktopText(locale, 'git_panel.land_confirm_title'),
    label: desktopText(locale, 'git_panel.land_onto', { base }),
    description: desktopText(
      locale,
      ahead === 1 ? 'git_panel.land_confirm_description_one' : 'git_panel.land_confirm_description',
      { base, count: ahead },
    ),
  }
}

export function landingProgress(locale: DesktopLocale, view: LandingView) {
  if (view.phase === 'unavailable') return desktopText(locale, 'git_panel.land_status_unavailable')
  if (view.phase === 'known' && view.job?.state !== 'queued' && view.job?.state !== 'running')
    return null
  return landingStatusText(view, (key, params = {}) => {
    const args = Object.fromEntries(
      Object.entries(params).map(([name, value]) => [name, String(value)]),
    )
    return requestText(locale, { key, args }, desktopText(locale, 'git_panel.landing'))
  })
}

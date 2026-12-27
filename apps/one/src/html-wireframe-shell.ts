import type { HtmlWireframe } from './html-wireframe'

export type WireframeAssets = { template: string; base: string }

export function scriptJson(value: unknown) {
  return JSON.stringify(value)
    .replaceAll('<', '\\u003c')
    .replaceAll('\u2028', '\\u2028')
    .replaceAll('\u2029', '\\u2029')
}

export function wireframeShell(
  assets: WireframeAssets,
  document: HtmlWireframe,
  instance: string,
  theme: Record<string, string>,
  viewState: unknown = null,
) {
  const nonce = crypto.randomUUID().replaceAll('-', '')
  const config = scriptJson({
    instance,
    id: document.id,
    html: document.untrustedSource,
    screens: document.screens,
    base: assets.base,
    theme,
    viewState,
  })
  // Insert authored strings last, literally. Replacement tokens such as $&
  // in HTML must never expand to template contents.
  return assets.template.replaceAll('{{nonce}}', nonce).replace('{{config}}', () => config)
}

// Neither the trusted controller nor the authored srcdoc needs network access.
// WKWebView installs this rule before loading either document.
export const wireframeRules = JSON.stringify([
  { trigger: { 'url-filter': '.*' }, action: { type: 'block' } },
])

export function wireframeEvent(
  body: unknown,
  instance: string,
  document: string,
): Record<string, unknown> | null {
  if (typeof body !== 'string' || body.length > 65536) return null
  try {
    const message = JSON.parse(body)
    return message?.instance === instance &&
      message.document === document &&
      typeof message.type === 'string'
      ? message
      : null
  } catch {
    return null
  }
}

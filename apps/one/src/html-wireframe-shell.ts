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

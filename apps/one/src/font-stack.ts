export const defaultFamilies = { uiFontFamily: '.SystemUIFont', codeFontFamily: 'JetBrains Mono' }

export function fontStack(name: string, mono: boolean) {
  if (name === defaultFamilies.uiFontFamily) return '-apple-system, sans-serif'
  return JSON.stringify(name) + (mono ? ', monospace' : ', -apple-system, sans-serif')
}

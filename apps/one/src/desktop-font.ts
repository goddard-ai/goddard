export type FontAction = 'increase' | 'decrease' | 'reset'
export type FontSizes = { uiFontSize: number; codeFontSize: number; terminalFontSize: number }
export const defaultFonts: FontSizes = { uiFontSize: 14, codeFontSize: 13, terminalFontSize: 13 }
export const fontPresets = [11, 12, 13, 14, 15, 16, 18, 20]
export function fontAction(
  event: Pick<
    KeyboardEvent,
    'key' | 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey' | 'isComposing' | 'defaultPrevented'
  >,
): FontAction | null {
  if (
    !event.metaKey ||
    event.ctrlKey ||
    event.altKey ||
    event.isComposing ||
    event.defaultPrevented
  )
    return null
  if (event.key === '=' || event.key === '+') return 'increase'
  if (event.shiftKey) return null
  if (event.key === '-') return 'decrease'
  if (event.key === '0') return 'reset'
  return null
}
// GPUI stores a matching terminal size as None. One stores resolved sizes,
// so equality restores the link without changing the preferences format.
export function editFontSize(fonts: FontSizes, field: keyof FontSizes, size: number): FontSizes {
  if (field === 'codeFontSize' && fonts.codeFontSize === fonts.terminalFontSize)
    return { ...fonts, codeFontSize: size, terminalFontSize: size }
  return { ...fonts, [field]: size }
}

export function adjustFonts(fonts: FontSizes, action: FontAction): FontSizes {
  if (action === 'reset') return { ...defaultFonts }
  const step = (size: number) =>
    (action === 'increase'
      ? fontPresets.find((value) => value > size)
      : fontPresets.findLast((value) => value < size)) ?? size
  return {
    uiFontSize: step(fonts.uiFontSize),
    codeFontSize: step(fonts.codeFontSize),
    terminalFontSize: step(fonts.terminalFontSize),
  }
}

export function storedFonts(raw: string | null, base: FontSizes): FontSizes {
  if (raw) {
    try {
      const { uiFontSize, codeFontSize, terminalFontSize } = JSON.parse(raw)
      if (
        [uiFontSize, codeFontSize, terminalFontSize].every(
          (size) => Number.isFinite(size) && size >= 9 && size <= 24,
        )
      )
        return { uiFontSize, codeFontSize, terminalFontSize }
    } catch {}
  }
  return {
    uiFontSize: base.uiFontSize,
    codeFontSize: base.codeFontSize,
    terminalFontSize: base.terminalFontSize,
  }
}

export const fontCommands = {
  increase: 'font.all_increase',
  decrease: 'font.all_decrease',
  reset: 'font.reset',
  uiIncrease: 'font.ui_increase',
  uiDecrease: 'font.ui_decrease',
  codeIncrease: 'font.code_increase',
  codeDecrease: 'font.code_decrease',
  terminalIncrease: 'font.terminal_increase',
  terminalDecrease: 'font.terminal_decrease',
} as const
export type FontAction = keyof typeof fontCommands
export const fontActions = Object.keys(fontCommands) as FontAction[]
export function isFontAction(value: unknown): value is FontAction {
  return typeof value === 'string' && Object.hasOwn(fontCommands, value)
}

export type FontSizes = { uiFontSize: number; codeFontSize: number; terminalFontSize: number }
export const defaultFonts: FontSizes = { uiFontSize: 14, codeFontSize: 13, terminalFontSize: 13 }
export const fontPresets = [11, 12, 13, 14, 15, 16, 18, 20]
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
    (action === 'increase' || action.endsWith('Increase')
      ? fontPresets.find((value) => value > size)
      : fontPresets.findLast((value) => value < size)) ?? size
  if (action === 'uiIncrease' || action === 'uiDecrease')
    return editFontSize(fonts, 'uiFontSize', step(fonts.uiFontSize))
  if (action === 'codeIncrease' || action === 'codeDecrease')
    return editFontSize(fonts, 'codeFontSize', step(fonts.codeFontSize))
  if (action === 'terminalIncrease' || action === 'terminalDecrease')
    return editFontSize(fonts, 'terminalFontSize', step(fonts.terminalFontSize))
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

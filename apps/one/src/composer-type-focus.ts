// Only an unhandled printable key can start a draft. Keep layout text intact,
// including Option characters and Ctrl+Alt (AltGr).
export function composerTypingText(event: KeyboardEvent, active: Element | null) {
  const { key, code } = event
  if (
    event.defaultPrevented ||
    event.isComposing ||
    event.metaKey ||
    (event.ctrlKey && !event.altKey) ||
    event.getModifierState?.('Fn') ||
    !key ||
    key.length > 2 ||
    [...key].length !== 1 ||
    /[\p{Cc}\p{Cs}]/u.test(key)
  )
    return
  if (event.altKey && !event.ctrlKey && !event.shiftKey && (code === 'Space' || code === 'KeyM'))
    return
  for (const element of [event.target as Element | null, active]) {
    if (
      element?.closest?.(
        'input, textarea, select, [contenteditable], [role="textbox"], [role="combobox"], [data-terminal-drop], iframe, webview',
      )
    )
      return
    if (
      key === ' ' &&
      element?.closest?.(
        'button, [role="button"], [role="checkbox"], [role="switch"], [role="tab"]',
      )
    )
      return
  }
  return key
}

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

export function outsideComposerEnter(event: KeyboardEvent, active: Element | null) {
  if (
    event.key !== 'Enter' ||
    event.defaultPrevented ||
    event.isComposing ||
    event.repeat ||
    event.ctrlKey ||
    event.altKey ||
    event.shiftKey ||
    event.getModifierState?.('Fn')
  )
    return
  for (const element of [event.target as Element | null, active]) {
    if (
      element?.closest?.(
        'input, textarea, select, [contenteditable], [role="textbox"], [role="combobox"], [data-terminal-drop], iframe, webview, a, button, summary, [role="button"], [role="checkbox"], [role="switch"], [role="tab"], [role="option"], [role="treeitem"], [role="link"], [role="slider"], [role="menuitem"], [tabindex="0"]',
      )
    )
      return
  }
  return event.metaKey ? 'steer' : 'send'
}

type Target = { taskId: string; client: object | null }
function matches(target: Target | undefined, panel: Target) {
  return !!panel.client && target?.client === panel.client && target.taskId === panel.taskId
}

// A panel draft takes Enter even after focus moves to the transcript. Plain
// typing instead follows focus, independently of which task last sent.
export function composerRouting() {
  let focused: Target | undefined
  let sent: Target | undefined
  return {
    focus(panel?: Target) {
      focused = panel
    },
    submit(panel?: Target) {
      sent = panel
    },
    typing<T extends Target>(main?: T, panel?: T) {
      return panel && matches(focused, panel) ? panel : main
    },
    enter<T extends Target & { empty(): boolean }>(main?: T, panel?: T) {
      return panel && (!panel.empty() || matches(sent, panel)) ? panel : main
    },
  }
}

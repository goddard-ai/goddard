export type BrowserTab = { id: string; url: string; scope: string; label?: string }
export type BrowserTabs = { tabs: BrowserTab[]; selected: Record<string, string> }

export function addBrowserTab(state: BrowserTabs, tab: BrowserTab): BrowserTabs {
  return { tabs: [...state.tabs, tab], selected: { ...state.selected, [tab.scope]: tab.id } }
}

export function labelBrowserTab(state: BrowserTabs, id: string, label: string): BrowserTabs {
  const current = state.tabs.find((tab) => tab.id === id)
  if (!current || current.label === label) return state
  return { ...state, tabs: state.tabs.map((tab) => (tab === current ? { ...tab, label } : tab)) }
}

export function closeBrowserTab(state: BrowserTabs, tab: BrowserTab): BrowserTabs {
  const tabs = state.tabs.filter((item) => item.id !== tab.id)
  if (state.selected[tab.scope] !== tab.id) return { ...state, tabs }
  const siblings = state.tabs.filter((item) => item.scope === tab.scope)
  const index = siblings.findIndex((item) => item.id === tab.id)
  const next = siblings[index + 1] ?? siblings[index - 1]
  const selected = { ...state.selected }
  if (next) selected[tab.scope] = next.id
  else delete selected[tab.scope]
  return { tabs, selected }
}

export function browserAddress(input: string) {
  const text = input.trim()
  if (!text) return
  const host = text.split(/[/?#]/)[0].replace(/:\d+$/, '')
  const local = /^(localhost|\[::1\]|\d+(?:\.\d+){3})$/i.test(host)
  const explicit = /^https?:\/\//i.test(text)
  if (!explicit && /^[a-z][\w+.-]*:(?!\d)/i.test(text)) return
  if (!explicit && (/\s/.test(text) || (!local && !/^[a-z0-9-]+(?:\.[a-z0-9-]+)+$/i.test(host)))) {
    const query = encodeURIComponent(text)
      .replace(/%20/g, '+')
      .replace(/[!'()*]/g, (c) => '%' + c.charCodeAt(0).toString(16).toUpperCase())
    return 'https://www.google.com/search?q=' + query
  }
  try {
    const url = new URL(explicit ? text : (local ? 'http://' : 'https://') + text)
    if (url.username || url.password) return
    return url.href
  } catch {
    return
  }
}

export function searchUrl(text: string) {
  const query = encodeURIComponent(text)
    .replace(/%20/g, '+')
    .replace(/[!'()*]/g, (c) => '%' + c.charCodeAt(0).toString(16).toUpperCase())
  return 'https://www.google.com/search?q=' + query
}

export function browserAddress(input: string) {
  const text = input.trim()
  if (!text) return
  const host = text.split(/[/?#]/)[0].replace(/:\d+$/, '')
  const local = /^(localhost|\[::1\]|\d+(?:\.\d+){3})$/i.test(host)
  const explicit = /^https?:\/\//i.test(text)
  if (!explicit && /^[a-z][\w+.-]*:(?!\d)/i.test(text)) return
  if (!explicit && (/\s/.test(text) || (!local && !/^[a-z0-9-]+(?:\.[a-z0-9-]+)+$/i.test(host)))) {
    return searchUrl(text)
  }
  try {
    const url = new URL(explicit ? text : (local ? 'http://' : 'https://') + text)
    if (url.username || url.password) return
    return url.href
  } catch {
    return
  }
}

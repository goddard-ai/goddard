import { md5 } from 'js-md5'

/** Match the desktop commit card's GitHub and Gravatar lookup. */
export function commitAuthorAvatar(email: string): string | null {
  const address = email.trim().replace(/[A-Z]/g, (letter) => letter.toLowerCase())
  if (!address) return null
  const suffix = '@users.noreply.github.com'
  if (address.endsWith(suffix)) {
    const username = address.slice(0, -suffix.length).split('+').at(-1)
    if (username) return `https://github.com/${encodeURIComponent(username)}.png?size=64`
  }
  return `https://www.gravatar.com/avatar/${md5(address)}?s=64&d=identicon`
}

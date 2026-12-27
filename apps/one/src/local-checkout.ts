// The managed macOS daemon can return Git's /private/var or /private/tmp
// spelling for a checkout originally registered under /var or /tmp.
// Only compare aliases locally. Keep daemon paths intact on the wire.
export function localCheckoutKey(path: string) {
  return path.replace(/^\/private(?=\/(?:var|tmp|etc)(?:\/|$))/, '')
}

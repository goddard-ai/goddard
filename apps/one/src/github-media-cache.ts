import { githubMediaUrl } from './github-media'

// Only a fixed shell program runs. A signed attachment URL travels on stdin
// as a single curl config line, never in the argument list or a cache filename.
export const cacheMediaScript = String.raw`
set -eu
umask 077
dir=$1
file=$2
IFS= read -r config
mkdir -p "$dir"
cd "$dir"
[ ! -L "$file" ] || exit 1
if [ -s "$file" ] && [ -f "$file" ]; then exit 0; fi
part=$(mktemp .download.XXXXXXXX)
trap 'rm -f "$part"' EXIT
(
  ulimit -f 40960
  printf '%s\n' "$config" | /usr/bin/curl --disable --globoff --silent --fail --location --proto '=https' --proto-redir '=https' \
    --max-redirs 5 --max-filesize 20971520 --max-time 20 --output "$part" --config -
)
[ -s "$part" ] && [ "$(stat -f %z "$part")" -le 20971520 ] || exit 1
mv -f "$part" "$file"
# Only the digest-named files in this dedicated cache are eviction targets.
stat -f '%m %z %N' *.media | sort -rn | awk -v keep="$file" -v total="$(stat -f %z "$file")" '$3 != keep {total += $2; if (total > 268435456) print $3}' |
while IFS= read -r old; do
  if printf '%s\n' "$old" | grep -Eq '^[0-9a-f]{64}\.media$'; then rm -f "$old"; fi
done
`

export async function mediaFile(url: string) {
  const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(url))
  return (
    Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, '0')).join('') + '.media'
  )
}

type Job = { listeners: Set<(path: string | null) => void> }

// Serialize writes and pruning. A queued download with no viewers is skipped.
export function githubMediaCache(load: (url: string) => Promise<string | null>) {
  const pending = new Map<string, Job>()
  let tail = Promise.resolve()
  return (source: string, listener: (path: string | null) => void) => {
    const url = githubMediaUrl(source)
    if (!url) {
      listener(null)
      return () => {}
    }
    let job = pending.get(url)
    if (!job) {
      const listeners = new Set<(path: string | null) => void>()
      job = { listeners }
      pending.set(url, job)
      tail = tail.then(async () => {
        let path = null
        try {
          if (listeners.size) path = await load(url)
        } catch {
          // Failed attachments retain a link to the original.
        }
        pending.delete(url)
        for (const receive of listeners) receive(path)
      })
    }
    const { listeners } = job
    listeners.add(listener)
    return () => {
      listeners.delete(listener)
    }
  }
}

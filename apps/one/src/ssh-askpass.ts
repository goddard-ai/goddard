// Each master has its own private control directory. The ssh child never
// inherits the app's input stream. Only askpass receives the one-line reply.
export const askpassRelay = String.raw`
set +x
umask 077
dir=$1
shift
export SSH_ASKPASS="$dir/askpass" SSH_ASKPASS_REQUIRE=force DISPLAY=goddard:0
export GODDARD_PROMPT="$dir/prompt" GODDARD_REPLY="$dir/reply"
/usr/bin/mkfifo "$GODDARD_PROMPT" "$GODDARD_REPLY" || exit 1
/bin/cat > "$SSH_ASKPASS" <<'HELPER' || exit 1
#!/bin/bash
set +x
prompt=$(printf '%s' "$1" | /usr/bin/tr '\r\n' '  ')
exec 4<>"$GODDARD_REPLY" || exit 1
printf 'ask %s\n' "$prompt" > "$GODDARD_PROMPT" || exit 1
IFS= read -r -t 120 answer <&4 || exit 1
printf '%s\n' "$answer"
HELPER
/bin/chmod 700 "$SSH_ASKPASS" || exit 1
exec 3<>"$GODDARD_PROMPT" || exit 1
"$@" </dev/null >/dev/null 3>&- &
child=$!
trap 'kill "$child" 2>/dev/null; exit 1' HUP INT TERM
while kill -0 "$child" 2>/dev/null; do
  if IFS= read -r -t 1 line <&3; then
    case "$line" in
      'ask '*)
        printf '%s\n' "$line"
        IFS= read -r answer || answer=''
        printf '%s\n' "$answer" 1<> "$GODDARD_REPLY"
        unset answer
        ;;
    esac
  fi
done
wait "$child"
`

export type Askpass = (prompt: string, signal: AbortSignal) => Promise<string | null>

export function createAskpassReader(
  ask: Askpass,
  signal: AbortSignal,
  send: (reply: string) => void,
) {
  let buffer = ''
  let cancelled = false
  let pending = false
  return async (chunk: string) => {
    if (signal.aborted) return
    buffer += chunk
    if (buffer.length > 4096 || pending) throw new Error('Invalid SSH prompt.')
    if (!buffer.includes('\n')) return
    if (!/^ask [^\r\n\0]*\n$/.test(buffer)) throw new Error('Invalid SSH prompt.')
    const prompt = buffer.slice(4, -1)
    buffer = ''
    pending = true
    try {
      const answer = cancelled ? null : await ask(prompt, signal)
      if (signal.aborted) return
      if (
        answer === null ||
        /[\r\n\0]/.test(answer) ||
        new TextEncoder().encode(answer).length > 4095
      )
        cancelled = true
      send(cancelled ? '\n' : answer + '\n')
    } finally {
      pending = false
    }
  }
}

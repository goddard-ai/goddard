import type { CustomCommand } from '@waku/client'

const shells = new Map<string, string | null>([
  ['bash', '/bin/bash'],
  ['sh', '/bin/sh'],
  ['zsh', '/bin/zsh'],
  ['shell', null],
  ['shellscript', null],
])
const interpreters = new Map([
  ['python', 'python3 -'], ['python3', 'python3 -'], ['py', 'python3 -'],
  ['ruby', 'ruby -'], ['rb', 'ruby -'],
  ['javascript', 'node -'], ['js', 'node -'], ['node', 'node -'],
  ['perl', 'perl -'], ['pl', 'perl -'],
  ['php', 'php'], ['lua', 'lua -'], ['r', 'Rscript -'],
])

export function isRunnableCodeLanguage(language: string): boolean {
  const tag = language.trim().toLowerCase()
  return shells.has(tag) || interpreters.has(tag)
}

/** Keep fenced source literal when the selected language uses an interpreter. */
export function codeBlockCommand(language: string, code: string): CustomCommand | null {
  const tag = language.trim().toLowerCase()
  const shell = shells.get(tag)
  const interpreter = interpreters.get(tag)
  if (shell === undefined && !interpreter) return null

  let script = code
  if (interpreter) {
    const lines = new Set(code.split('\n').map((line) => line.trim()))
    let delimiter = 'GODDARD_RUN_EOF'
    while (lines.has(delimiter)) delimiter += 'X'
    script = `${interpreter} <<'${delimiter}'\n${code.trimEnd()}\n${delimiter}`
  }
  return {
    id: crypto.randomUUID(),
    icon: 'terminal',
    name: language,
    script,
    shell: shell ?? null,
    close_on_success: false,
  }
}

import { expect, test } from 'bun:test'
import { codeBlockCommand } from './code-block-command'

test('code block launches keep explicit shells and quote interpreted source literally', () => {
  expect(codeBlockCommand(' Bash ', 'printf hello\n')).toMatchObject({
    shell: '/bin/bash', script: 'printf hello\n', close_on_success: false,
  })
  expect(codeBlockCommand('shellscript', 'echo hi')?.shell).toBeNull()
  expect(codeBlockCommand('Python', 'GODDARD_RUN_EOF\nprint("$HOME")\n')?.script).toBe(
    "python3 - <<'GODDARD_RUN_EOFX'\nGODDARD_RUN_EOF\nprint(\"$HOME\")\nGODDARD_RUN_EOFX",
  )
  expect(codeBlockCommand('console', '$ ls')).toBeNull()
  expect(codeBlockCommand('rust', 'fn main() {}')).toBeNull()
})

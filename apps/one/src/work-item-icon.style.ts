import { css } from '../styled-system/css/index.mjs'

export default {
  icon: css({ flexShrink: 0 }),
  open: css({ color: 'var(--diff-add)' }),
  done: css({ color: 'var(--done)' }),
  closed: css({ color: 'var(--diff-remove)' }),
  muted: css({ color: 'var(--text-tertiary)' }),
}

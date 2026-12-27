import { css } from '../styled-system/css/index.mjs'

const control = {
  display: 'flex',
  alignItems: 'center',
  gap: '5px',
  height: '22px',
  padding: '0 7px',
  color: 'var(--text-secondary)',
  fontSize: 'calc(11.5px * var(--ui-font-scale, 1))',
} as const

export default {
  action: css({
    ...control,
    background: 'transparent',
    border: 0,
    borderRadius: '6px',
    _hover: { background: 'var(--selected)', color: 'var(--text)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  status: css(control),
  pushed: css({ ...control, color: 'var(--text-ghost)' }),
  success: css({ display: 'flex', color: 'var(--diff-add)' }),
}

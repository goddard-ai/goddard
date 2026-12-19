import { css } from '../styled-system/css/index.mjs'

export default {
  heading: css({ display: 'flex', alignItems: 'center', minWidth: 0 }),
  slot: css({
    width: '20px',
    height: '22px',
    flexShrink: 0,
    display: 'flex',
    justifyContent: 'flex-end',
    alignItems: 'center',
  }),
  eye: css({
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    width: 0,
    height: '20px',
    overflow: 'hidden',
    padding: 0,
    border: 0,
    borderRadius: '4px',
    background: 'transparent',
    opacity: 0,
    cursor: 'default',
    _hover: { background: 'var(--selected)' },
    _focusVisible: { width: '20px', opacity: 1, outline: '2px solid var(--accent)' },
  }),
  eyeVisible: css({ width: '20px', opacity: 1 }),
  eyeActive: css({ color: 'var(--accent)' }),
  eyeInactive: css({ color: 'var(--text-secondary)' }),
}

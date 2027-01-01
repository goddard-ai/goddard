import { css } from '../styled-system/css/index.mjs'
export default {
  toggle: css({
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    flex: 'none',
    cursor: 'default',
    height: '26px',
    width: '26px',
    borderRadius: '8px',
    border: 0,
    background: 'transparent',
    color: 'var(--text-tertiary)',
    _hover: { background: 'var(--overlay, var(--selected))' },
    _active: { background: 'var(--overlay-strong, var(--selected))' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  tip: css({
    background: 'var(--raised)',
    color: 'var(--text)',
    padding: '6px 9px',
    border: '1px solid var(--hairline)',
    borderRadius: '8px',
    fontSize: '12px',
  }),
}

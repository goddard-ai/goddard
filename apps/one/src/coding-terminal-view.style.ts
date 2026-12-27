import { css } from '../styled-system/css/index.mjs'
export default {
  frame: css({
    position: 'relative',
    display: 'flex',
    flexDirection: 'column',
    height: '280px',
    marginTop: '4px',
    border: '1px solid var(--hairline)',
  }),
  error: css({ color: 'var(--diff-remove)', padding: '8px 32px 8px 8px' }),
  close: css({
    position: 'absolute',
    right: '6px',
    top: '6px',
    width: '24px',
    height: '24px',
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    borderRadius: '6px',
    background: 'var(--raised)',
    color: 'var(--text-secondary)',
    _hover: { background: 'var(--selected)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
}

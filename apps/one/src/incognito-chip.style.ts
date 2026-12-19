import { css } from '../styled-system/css/index.mjs'

export default {
  chip: css({
    height: '26px',
    padding: '0 7px',
    borderRadius: '8px',
    display: 'inline-flex',
    alignItems: 'center',
    gap: '6px',
    fontSize: '13px',
    lineHeight: '16px',
    color: 'var(--text-secondary)',
  }),
  close: css({
    width: '16px',
    height: '16px',
    border: 0,
    borderRadius: '4px',
    background: 'transparent',
    color: 'var(--text-secondary)',
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    _hover: { background: 'var(--selected)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
}

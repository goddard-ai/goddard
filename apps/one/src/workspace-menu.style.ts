import { css } from '../styled-system/css/index.mjs'

export default {
  menu: css({
    minWidth: '190px',
    padding: '4px',
    border: '1px solid var(--hairline)',
    borderRadius: '8px',
    background: 'var(--raised)',
    color: 'var(--text)',
  }),
  menuItem: css({
    display: 'flex',
    alignItems: 'center',
    gap: '8px',
    padding: '5px 8px',
    borderRadius: '4px',
    _hover: { background: 'var(--selected)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  appIcon: css({ width: '14px', height: '14px', flexShrink: 0 }),
  submenuArrow: css({ marginLeft: 'auto', flexShrink: 0 }),
  menuSeparator: css({
    height: '1px',
    marginY: '4px',
    background: 'var(--hairline)',
  }),
}

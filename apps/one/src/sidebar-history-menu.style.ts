import { css } from '../styled-system/css/index.mjs'
import menu from './desktop-home.style'

export default {
  trigger: css({
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    width: '20px',
    height: '20px',
    borderRadius: '8px',
    flexShrink: 0,
    color: 'var(--text-secondary)',
    background: 'transparent',
    border: 'none',
    padding: 0,
    _hover: { background: 'var(--selected)' },
    _active: { background: 'var(--selected)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
    '&[aria-expanded=true]': { background: 'var(--selected)' },
  }),
  popup: menu.taskMenu,
  item: menu.taskMenuItem,
  check: css({ width: '12px', display: 'flex' }),
  value: css({ marginLeft: 'auto', color: 'var(--text-secondary)' }),
  separator: css({ height: '1px', background: 'var(--hairline)', margin: '4px' }),
}

import { css } from '../styled-system/css/index.mjs'

export default {
  shortcut: css({ marginLeft: 'auto', paddingLeft: '20px', color: 'var(--text-ghost)' }),
  trigger: css({ display: 'contents' }),
  keyboardItem: css({
    width: '100%',
    display: 'flex',
    alignItems: 'center',
    padding: '5px 8px',
    background: 'transparent',
    border: 0,
    borderRadius: '4px',
    textAlign: 'left',
    color: 'var(--text)',
    fontSize: 'calc(12px * var(--ui-font-scale, 1))',
    _hover: { background: 'var(--selected)' },
    _focus: {
      background: 'var(--selected)',
      outline: '2px solid var(--accent)',
      outlineOffset: '-2px',
    },
    _disabled: { color: 'var(--text-ghost)', background: 'transparent' },
  }),
  menu: css({
    minWidth: '190px',
    padding: '4px',
    border: '1px solid var(--hairline)',
    borderRadius: '8px',
    background: 'var(--raised)',
    color: 'var(--text)',
  }),
  item: css({
    padding: '5px 8px',
    borderRadius: '4px',
    _hover: { background: 'var(--selected)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  separator: css({
    height: '1px',
    marginY: '4px',
    background: 'var(--hairline)',
  }),
}

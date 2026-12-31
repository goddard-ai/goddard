import { css } from '../styled-system/css/index.mjs'

export default {
  trigger: css({
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'space-between',
    width: '116px',
    height: '27px',
    paddingInline: '10px',
    flexShrink: 0,
    border: '1px solid var(--border-strong, var(--hairline))',
    borderRadius: '8px',
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
    '&[data-font=true]': { width: '180px' },
    '&[data-count=true]': { width: '100px' },
    '&[data-day=true]': { width: '220px' },
    '&[data-wide=true]': { width: '160px' },
    _focusVisible: { outline: '2px solid var(--accent)' },
    _hover: { background: 'var(--overlay)' },
  }),
}

import { css } from '../styled-system/css/index.mjs'

export default {
  counter: css({
    display: 'flex',
    alignItems: 'center',
    flex: 'none',
    height: '26px',
    padding: '0 6px',
    gap: '5px',
    fontFamily: 'var(--code-font-family, monospace)',
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
    color: 'var(--text-tertiary)',
    whiteSpace: 'nowrap',
  }),
  dot: css({
    width: '6px',
    height: '6px',
    borderRadius: '50%',
    background: 'var(--text-ghost)',
    '&[data-tone=success]': { background: 'var(--success)' },
    '&[data-tone=warning]': { background: 'var(--warning)' },
    '&[data-tone=danger]': { background: 'var(--danger)' },
  }),
}

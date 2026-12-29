import { css } from '../styled-system/css/index.mjs'
import toolbar from './workspace-review-toolbar.style'

export default {
  target: css({
    borderRadius: '8px',
    '&[data-drop=true]': { background: 'var(--selected)' },
  }),
  preview: css({
    position: 'fixed',
    zIndex: 80,
    pointerEvents: 'none',
    display: 'flex',
    alignItems: 'center',
    gap: '5px',
    height: '24px',
    paddingLeft: '6px',
    paddingRight: '10px',
    borderRadius: '8px',
    border: '1px solid var(--hairline)',
    background: 'var(--composer)',
    color: 'var(--text-secondary)',
    fontSize: 'calc(12.5px * var(--ui-font-scale, 1))',
    whiteSpace: 'nowrap',
  }),
  folder: css({ display: 'flex', color: 'var(--text-tertiary)' }),
  hint: toolbar.tip,
}

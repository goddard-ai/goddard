import { css } from '../styled-system/css/index.mjs'

export default {
  badge: css({
    display: 'flex',
    flex: 'none',
    alignItems: 'center',
    gap: '4px',
    height: '22px',
    paddingInline: '6px',
    borderRadius: '8px',
    background: 'var(--overlay)',
    fontSize: '12.5px',
    color: 'var(--text-secondary)',
    '& svg': { color: 'var(--text-tertiary)' },
  }),
}

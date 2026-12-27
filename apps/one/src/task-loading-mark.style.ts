import { css } from '../styled-system/css/index.mjs'

export default {
  root: css({
    display: 'flex',
    flex: 1,
    width: '100%',
    alignItems: 'center',
    justifyContent: 'center',
  }),
  mark: css({
    width: 'calc(54px * var(--ui-font-scale, 1))',
    height: 'calc(42.3px * var(--ui-font-scale, 1))',
    color: 'var(--text-tertiary)',
    animation: 'task-loading-pulse 1600ms ease-in-out infinite',
    '@media (prefers-reduced-motion: reduce)': { animation: 'none', opacity: 0.65 },
  }),
}

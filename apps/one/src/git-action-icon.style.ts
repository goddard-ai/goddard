import { css } from '../styled-system/css/index.mjs'

export default {
  loading: css({
    animation: 'spin 1.5s linear infinite',
    '@media (prefers-reduced-motion: reduce)': { animation: 'none' },
  }),
}

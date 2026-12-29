import { css } from '../styled-system/css/index.mjs'

export default {
  guided: css({
    '& p, & li, & td': {
      color: 'color-mix(in srgb, var(--text) var(--guided-reading-opacity, 100%), transparent)',
    },
    '& strong': { fontWeight: 600, color: 'var(--text)' },
    '& code, & pre': { color: 'var(--text)' },
  }),
}

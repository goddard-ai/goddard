import { css } from '../styled-system/css/index.mjs'

export default {
  image: css({
    width: '64px',
    height: '64px',
    objectFit: 'cover',
    borderRadius: '6px',
    background: 'var(--canvas)',
  }),
  transcriptImage: css({
    width: '96px',
    height: '80px',
    objectFit: 'cover',
    borderRadius: '10px',
    background: 'var(--canvas)',
  }),
}

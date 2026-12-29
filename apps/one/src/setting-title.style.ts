import { css } from '../styled-system/css/index.mjs'

export default {
  link: css({
    cursor: 'pointer',
    _hover: { color: 'var(--accent)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
}

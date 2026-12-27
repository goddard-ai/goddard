import { css } from '../styled-system/css/index.mjs'

export default {
  viewport: css({
    flex: 1,
    minWidth: 0,
    minHeight: 0,
    position: 'relative',
    overflow: 'hidden',
    cursor: 'default',
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    _focusVisible: { outline: '2px solid var(--accent)', outlineOffset: '-2px' },
  }),
  image: css({ position: 'absolute', objectFit: 'contain', maxWidth: 'none', maxHeight: 'none' }),
  message: css({ padding: '24px', fontSize: '12.5px', color: 'var(--text-tertiary)' }),
}

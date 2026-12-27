import { css } from '../styled-system/css/index.mjs'
import card from './inference-settings-card.style'

export default {
  ...card,
  line: css({ display: 'flex', alignItems: 'center', gap: '10px' }),
  mark: css({
    position: 'relative',
    width: '32px',
    height: '32px',
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
  }),
  dot: css({
    position: 'absolute',
    bottom: '-2px',
    right: '-2px',
    width: '10px',
    height: '10px',
    borderRadius: '50%',
    border: '2px solid var(--raised)',
    background: 'var(--text-ghost)',
    '&[data-state=enabled]': { background: 'var(--success)' },
    '&[data-state=disabled]': { background: 'var(--warning)' },
  }),
  expand: css({
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    width: '26px',
    height: '26px',
    borderRadius: '6px',
    background: 'transparent',
    color: 'var(--text-secondary)',
    _hover: { background: 'var(--selected)' },
    _focusVisible: { outline: '2px solid var(--accent)' },
  }),
  editor: css({
    display: 'flex',
    flexDirection: 'column',
    gap: '5px',
    marginTop: '10px',
    paddingLeft: '42px',
  }),
}

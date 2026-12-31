import { defineDesktop } from 'one/desktop'

export default defineDesktop({
  commands: {
    closeSurface: { label: 'Close', shortcut: 'Mod+W' },
    minimize: { role: 'minimize' },
    zoom: { role: 'zoom' },
    bringAllToFront: { role: 'bringAllToFront' },
  },
  menu: [{ label: 'Window', items: ['closeSurface', 'minimize', 'zoom', '-', 'bringAllToFront'] }],
  windows: {
    main: {
      route: '/',
      title: 'Goddard',
      size: [1380, 880],
      minSize: [980, 680],
      restore: true,
    },
  },
})

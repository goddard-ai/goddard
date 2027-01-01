import type { OneProjectOptions } from 'one'

export default {
  app: {
    name: 'Goddard',
  },
  native: {
    app: {
      notifications: {},
      speech: {
        microphone:
          'Goddard uses the microphone for local dictation, to hear “Go ahead” for waiting Boss messages, and to wait for quiet before speaking.',
        recognition: 'Goddard recognizes “Go ahead” on this Mac to play waiting Boss voice messages.',
      },
    },
  },
  router: {
    root: 'app',
    // Keep external URLs in desktopLinks. Routing them as pages unmounts the workspace.
    linking: { prefixes: ['/'] },
    ignoredRouteFiles: ['**/*.style.ts', '**/*.style.tsx'],
  },
} satisfies OneProjectOptions

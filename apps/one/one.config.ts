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
          'Goddard uses the microphone for local composer dictation and to hear “Go ahead” while a Boss voice message is waiting.',
        recognition: 'Goddard recognizes “Go ahead” on this Mac to play waiting Boss voice messages.',
      },
    },
  },
  router: {
    root: 'app',
    ignoredRouteFiles: ['**/*.style.ts', '**/*.style.tsx'],
  },
} satisfies OneProjectOptions

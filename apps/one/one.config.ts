import type { OneProjectOptions } from 'one'

export default {
  app: {
    name: 'Goddard',
  },
  native: { app: { notifications: {} } },
  router: {
    root: 'app',
    ignoredRouteFiles: ['**/*.style.ts', '**/*.style.tsx'],
  },
} satisfies OneProjectOptions

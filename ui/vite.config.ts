import { defineConfig } from 'vite'

const target = 'http://127.0.0.1:8080'

export default defineConfig(async ({ mode }) => ({
  // `npm run dev:mock` answers the API from memory. It never reaches the build.
  plugins: mode === 'mock' ? [(await import('./dev/mock.ts')).mock()] : [],
  build: { outDir: 'dist', emptyOutDir: true, assetsInlineLimit: 0 },
  server: {
    fs: { allow: ['..'] }, // the help texts are in ../docs/help
    proxy: mode === 'mock' ? undefined : { '/api': target, '/v1': target, '/metrics': target },
  },
}))

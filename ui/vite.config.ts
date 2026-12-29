import { readdirSync, readFileSync } from 'node:fs'
import { defineConfig, type Plugin } from 'vite'

const target = 'http://127.0.0.1:8080'

/** What pdf.js fetches while it reads a PDF: character maps, fonts, and its decoders without WebAssembly. */
function pdfFiles(): Plugin {
  const from = new URL('./node_modules/pdfjs-dist/', import.meta.url)
  const { version } = JSON.parse(readFileSync(new URL('package.json', from), 'utf8')) as { version: string }
  return {
    name: 'pdf-files',
    generateBundle() {
      const files = [
        ...['cmaps', 'standard_fonts'].flatMap((d) => readdirSync(new URL(d, from)).map((f) => [d + '/' + f, d + '/' + f])),
        ...['jbig2_nowasm_fallback.js', 'openjpeg_nowasm_fallback.js', 'LICENSE_JBIG2', 'LICENSE_OPENJPEG'].map((f) => ['wasm/' + f, f]),
      ]
      // The version is in the path: browsers keep what is under /assets/ for good.
      for (const [file, as] of files) this.emitFile({ type: 'asset', fileName: `assets/pdfjs-${version}/${as}`, source: readFileSync(new URL(file, from)) })
    },
  }
}

/** The licence of the library that draws 3D models travels with it. */
function threeLicence(): Plugin {
  const from = new URL('./node_modules/three/', import.meta.url)
  const { version } = JSON.parse(readFileSync(new URL('package.json', from), 'utf8')) as { version: string }
  return {
    name: 'three-licence',
    generateBundle() {
      this.emitFile({ type: 'asset', fileName: `assets/three-${version}.LICENSE.txt`, source: readFileSync(new URL('LICENSE', from)) })
    },
  }
}

export default defineConfig(async ({ mode }) => ({
  // `npm run dev:mock` answers the API from memory. It never reaches the build.
  plugins: [pdfFiles(), threeLicence(), ...(mode === 'mock' ? [(await import('./dev/mock.ts')).mock()] : [])],
  build: { outDir: 'dist', emptyOutDir: true, assetsInlineLimit: 0 },
  server: {
    fs: { allow: ['..'] }, // the help texts are in ../docs/help
    proxy: mode === 'mock' ? undefined : { '/api': target, '/v1': target, '/metrics': target },
  },
}))

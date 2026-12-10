import { readFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import { pathToFileURL } from 'node:url'

const files = new Map([
  ['/', ['text/html', new URL('./index.html', import.meta.url)]],
  ['/demo.mjs', ['text/javascript', new URL('./app.mjs', import.meta.url)]],
  ['/tracer.mjs', ['text/javascript', new URL('../tracer.mjs', import.meta.url)]],
  ['/vue.mjs', ['text/javascript', new URL('../node_modules/vue/dist/vue.esm-browser.js', import.meta.url)]],
])

export async function startDemo(port = 0) {
  const server = createServer(async (req, res) => {
    const file = files.get(new URL(req.url, 'http://127.0.0.1').pathname)
    if (!file) {
      res.writeHead(404).end()
      return
    }
    try {
      const [type, path] = file
      res.writeHead(200, { 'content-type': type, 'cache-control': 'no-store' }).end(await readFile(path))
    }
    catch {
      res.destroy()
    }
  })
  await new Promise((resolve, reject) => {
    server.once('error', reject)
    server.listen(port, '127.0.0.1', resolve)
  })
  return { server, origin: `http://127.0.0.1:${server.address().port}` }
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const { origin } = await startDemo(4173)
  console.log(`Fresh result: ${origin}/?record=1`)
  console.log(`Stable result: ${origin}/?record=1&stable=1`)
}

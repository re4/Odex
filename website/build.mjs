import { cp, mkdir, readFile, writeFile } from 'node:fs/promises'
import { fileURLToPath } from 'node:url'

process.chdir(fileURLToPath(new URL('.', import.meta.url)))

const repo = 'https://github.com/re4/Odex'
const { version, installer } = JSON.parse(await readFile('release.json', 'utf8'))
if (!/^\d+\.\d+\.\d+$/.test(version) || installer !== `Odex_${version}_x64-setup.exe`) {
  throw new Error('Check the Windows installer and release version in release.json')
}

const fields = {
  repo,
  version,
  installer: `${repo}/releases/download/v${version}/${installer}`,
  swarm: version.localeCompare('0.2.7', 'en', { numeric: true }) < 0 ? '0.2.7 preview' : 'Since 0.2.7',
}

await mkdir('dist', { recursive: true })
await cp('public', 'dist', { recursive: true })
for (const file of ['index.html', '404.html']) {
  const template = await readFile(`public/${file}`, 'utf8')
  const html = template.replace(/{{(\w+)}}/g, (_, key) => {
    if (!Object.hasOwn(fields, key)) throw new Error(`Unknown field ${key}`)
    return fields[key]
  })
  await writeFile(`dist/${file}`, html)
}

// Keep the site and the project README on the same high-resolution screenshots.
for (const view of ['review', 'swarm']) {
  await cp(`../docs/images/${view}-dark.png`, `dist/images/${view}.png`)
}
await cp('../desktop/renderer/src/assets/orbit-dark.webp', 'dist/images/orbit.webp')

for (const family of ['geist', 'geist-mono']) {
  const source = `node_modules/@fontsource-variable/${family}`
  await cp(`${source}/files/${family}-latin-wght-normal.woff2`, `dist/fonts/${family}.woff2`)
  await cp(`${source}/LICENSE`, `dist/fonts/${family}-license.txt`)
}
console.log(`Built getodex.app with the Windows v${version} download.`)

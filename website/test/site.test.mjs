import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync, readdirSync, statSync } from 'node:fs'
import { Script } from 'node:vm'

const read = path => readFileSync('dist/' + path, 'utf8')
const index = read('index.html')
const files = readdirSync('dist', { recursive: true }).map(path => path.replaceAll('\\', '/'))

test('Pages can serve the site with static assets and a real 404', () => {
  const config = JSON.parse(readFileSync('wrangler.jsonc', 'utf8'))
  assert.equal(config.pages_build_output_dir, './dist')
  assert(!files.includes('_worker.js'))
  assert(!files.includes('functions'))
  assert.match(read('404.html'), /href="\/"/)
  assert.match(read('_headers'), /script-src 'self'/)
  for (const name of files) {
    assert(statSync('dist/' + name).size <= 25 * 1024 * 1024, name)
  }
  new Script(read('site.js'))
})

test('every local destination, image, font and SVG reference exists', () => {
  for (const path of ['index.html', '404.html']) {
    const html = read(path)
    assert(!html.includes('{{'))
    const ids = [...html.matchAll(/ id="([^"]+)"/g)].map(match => match[1])
    assert.equal(ids.length, new Set(ids).size)
    for (const [, link] of html.matchAll(/(?:src|href)="([^"]+)"/g)) {
      if (link.startsWith('#')) assert(ids.includes(link.slice(1)), link)
      else if (link.startsWith('https:')) assert(['github.com', 'getodex.app', 'rogueintelligence.lol'].includes(new URL(link).hostname))
      else if (link !== '/') assert(files.includes(link.replace(/^\//, '')), link)
    }
  }
  for (const [, file] of read('site.css').matchAll(/url\("([^"]+)"\)/g)) assert(files.includes(file), file)
  for (const [, step] of read('site.js').matchAll(/file: '(\w+)'/g)) {
    assert(files.includes('images/' + step + '.png'), step)
  }
})

test('setup offers browser sign-in and a separate local vLLM guide', () => {
  assert(index.includes('href="https://rogueintelligence.lol/odex/connect"'))
  assert(index.includes('docs/vllm-setup.md'))
  assert(index.includes('http://localhost:8000/v1'))
})

test('both Windows buttons point at the same published installer', () => {
  const { version, installer } = JSON.parse(readFileSync('release.json', 'utf8'))
  const href = 'https://github.com/re4/Odex/releases/download/v' + version + '/' + installer
  assert.equal(index.split('href="' + href + '"').length - 1, 2)
  assert(index.includes('https://getodex.app/'))
})

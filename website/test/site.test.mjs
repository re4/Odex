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
    for (const [, link] of html.matchAll(/(?:src|href|poster)="([^"]+)"/g)) {
      if (link.startsWith('#')) assert(ids.includes(link.slice(1)), link)
      else if (link.startsWith('https:')) assert(['github.com', 'getodex.app', 'rogue.st'].includes(new URL(link).hostname))
      else if (link !== '/') assert(files.includes(link.split('#')[0].replace(/^\//, '')), link)
    }
  }
  for (const [, file] of read('site.css').matchAll(/url\("([^"]+)"\)/g)) assert(files.includes(file), file)
  for (const [, step] of read('site.js').matchAll(/file: '(\w+)'/g)) {
    assert(files.includes('images/' + step + '.png'), step)
  }
})

test('the gallery and both goal views ship the current desktop captures', () => {
  const slides = [...read('site.js').matchAll(/file: '(\w+)'/g)].map(m => m[1])
  const buttons = [...index.matchAll(/data-view="(\d+)"/g)].map(m => slides[Number(m[1])])
  assert.deepEqual(buttons, ['plan', 'goal', 'swarm', 'review'])
  assert(!/bookshop|0\.2\.7/i.test(index + read('site.js')))
  assert(index.includes('id="goals"') && index.includes('Persistent mode'))
  for (const [, name] of index.matchAll(/data-goal="(\w+)"/g)) {
    assert(files.includes('images/' + name + '.png'), name)
  }
  for (const file of [...slides, 'home']) {
    const png = readFileSync('dist/images/' + file + '.png')
    assert.equal(png.readUInt32BE(16), 2560, file)
    assert.equal(png.readUInt32BE(20), 1600, file)
  }
})

test('the Odive tour has a matching capture for each stop and never needs a microphone', () => {
  const section = index.match(/<section [^>]*id="odive"[\s\S]*?<\/section>/)[0]
  assert(index.includes('href="#odive"'))
  const buttons = [...section.matchAll(/aria-controls="odive-(\w+)" aria-pressed="(\w+)"/g)]
  assert.deepEqual(buttons.map(m => m[1]), ['voice', 'act', 'guide', 'models'])
  for (const [, step, pressed] of buttons) {
    const tag = section.match(new RegExp('<(?:img|video) id="odive-' + step + '"[^>]+>'))[0]
    assert.equal(pressed, step === 'voice' ? 'true' : 'false')
    assert.equal(tag.includes(' hidden'), step !== 'voice')
    assert(tag.includes('images/odive-' + step + '.png'))
    assert.match(tag, /(?:alt|aria-label)="[^"]+"/)
  }
  assert.match(section, /<video [^>]*muted playsinline preload="none"/)
  assert(!section.includes('autoplay'))
  const video = readFileSync('dist/media/odive-voice.mp4')
  assert.equal(video.toString('ascii', 4, 8), 'ftyp')
  assert(video.indexOf('moov') > 0 && video.indexOf('moov') < video.indexOf('mdat'))
  assert.match(read('_headers'), /Permissions-Policy: .*microphone=\(\)/)
  assert(!read('site.js').includes('getUserMedia'))
})

test('the walkthrough is on demand, captioned and seekable', () => {
  assert.match(read('_headers'), /media-src 'self' blob:/)
  assert.match(index, /<video [^>]*controls[^>]*preload="none"/)
  const [, src] = index.match(/<source src="([^"]+)" type="video\/mp4"/)
  const video = readFileSync('dist/' + src)
  assert.equal(video.toString('ascii', 4, 8), 'ftyp')
  assert(video.indexOf('moov') > 0 && video.indexOf('moov') < video.indexOf('mdat'))
  const [, captions] = index.match(/<track kind="captions" src="([^"]+)"/)
  const times = [...index.matchAll(/data-time="(\d+)"/g)].map(m => Number(m[1]))
  assert.equal(times[0], 0)
  assert(times.length >= 4 && times.every((t, i) => !i || t > times[i - 1]))
  const transcript = read(captions)
  assert.match(transcript, /^WEBVTT/)
  assert.match(transcript, /Select Resume/)
  for (const [, i] of index.matchAll(/data-movie="(\d+)"/g)) assert(Number(i) < times.length)
  assert(index.includes('href="' + src + '#t=' + times[3] + '"'))
})

test('setup offers browser sign-in and a separate local vLLM guide', () => {
  assert(index.includes('href="https://rogue.st/odex/connect"'))
  assert(index.includes('href="https://rogue.st/models"'))
  assert(index.includes('docs/vllm-setup.md'))
  assert(index.includes('http://localhost:8000/v1'))
})

test('both Windows buttons point at the same published installer', () => {
  const { version, installer } = JSON.parse(readFileSync('release.json', 'utf8'))
  const href = 'https://github.com/re4/Odex/releases/download/v' + version + '/' + installer
  assert.equal(index.split('href="' + href + '"').length - 1, 2)
  assert(index.includes('https://getodex.app/'))
})

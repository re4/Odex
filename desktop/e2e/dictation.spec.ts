import { test, expect } from '@playwright/test'
import { readFileSync } from 'node:fs'
import path from 'node:path'
import { engineReady, launch, startMock } from './harness'

test('dictation adds editable text, releases the mic, and never sends the message', async () => {
  test.skip(process.platform !== 'win32', 'Nemotron in the Windows package')
  const mock = await startMock([{ when: {}, reply: { kind: 'text', text: 'unexpected' } }])
  const app = await launch({ mockUrl: mock.url })
  try {
    const { page } = app
    await engineReady(page)
    await page.evaluate(() => {
      // Generate an audio-only stream. Never open a real device in a test.
      const w = window as any
      const ctx = new AudioContext()
      const tone = ctx.createOscillator()
      tone.start()
      navigator.mediaDevices.getUserMedia = async () => {
        await ctx.resume()
        const output = ctx.createMediaStreamDestination()
        tone.connect(output)
        w.capture = output.stream
        return output.stream
      }
      w.odex.transcribe = async (data: string) => {
        w.bytes = atob(data).length
        return 'hello'
      }
    })
    const box = page.getByRole('textbox', { name: 'Message' })
    const mic = page.getByRole('button', { name: 'Dictate message' })
    await box.fill('Please say now')
    await box.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(10, 10))
    await mic.click()
    const finish = page.getByRole('button', { name: 'Finish dictation' })
    await expect(finish).toBeVisible()
    await expect(page.locator('.voice-time')).toHaveText('0:01')
    await finish.click()
    await expect(box).toHaveValue('Please say hello now')
    await expect(mic).toBeVisible()
    expect(await page.evaluate(() => (window as any).bytes)).toBeGreaterThan(16000)
    expect(await page.evaluate(() => (window as any).capture.active)).toBe(false)
    await mic.click()
    await expect(finish).toBeVisible()
    await page.keyboard.press('Escape')
    await expect(mic).toBeVisible()
    await expect(box).toHaveValue('Please say hello now')
    expect(await page.evaluate(() => (window as any).capture.active)).toBe(false)
    expect((await mock.requests()).some(r => JSON.stringify(r.body).includes('Please say hello'))).toBe(false)
  } finally {
    await app.close()
    mock.stop()
  }
})

test('bundled Nemotron rejects silence and transcribes offline in Odive', async () => {
  test.skip(process.platform !== 'win32', 'Nemotron in the Windows package')
  const mock = await startMock([{ when: {}, reply: { kind: 'text', text: 'unexpected' } }])
  const app = await launch({ mockUrl: mock.url, settings: { odiveHotkey: '' } })
  try {
    await engineReady(app.page)
    const opened = app.app.waitForEvent('window')
    await app.page.getByRole('button', { name: 'Odive', exact: true }).click()
    const panel = await opened
    await engineReady(panel)
    await panel.getByRole('button', { name: 'Enable computer use' }).click()
    const mic = panel.getByRole('button', { name: 'Dictate message' })
    await expect(mic).toHaveAttribute('title', 'Dictate offline with Nemotron 3.5')
    const error = await panel.evaluate(async () => {
      try {
        await (window as any).odex.transcribe(btoa('\0'.repeat(32_000)))
      } catch (e) {
        return (e as Error).message
      }
      return ''
    })
    expect(error).toContain('No speech detected')

    // Optional upstream NeMo-Speech.cpp jfk.wav. Only the synthetic media stream
    // is connected to the recorder. No real microphone, speaker or hosted model.
    const sample = process.env.ODEX_SPEECH_TEST_WAV
    if (!sample) return
    await panel.evaluate(async (base64) => {
      const ctx = new AudioContext()
      const source = ctx.createBufferSource()
      source.buffer = await ctx.decodeAudioData(Uint8Array.from(atob(base64), (c) => c.charCodeAt(0)).buffer)
      const dest = ctx.createMediaStreamDestination()
      source.connect(dest)
      navigator.mediaDevices.getUserMedia = async () => {
        await ctx.resume()
        source.onended = () => { (window as any).sampleDone = true }
        source.start(ctx.currentTime + 0.25)
        return dest.stream
      }
    }, readFileSync(sample).toString('base64'))
    await mic.click()
    const box = panel.getByRole('textbox', { name: 'Odive message' })
    await expect(box).not.toHaveValue('', { timeout: 8_000 })
    expect(await panel.evaluate(() => !!(window as any).sampleDone)).toBe(false)
    await expect(box).toHaveAttribute('readonly', '')
    await expect(box).toHaveValue(/fellow Americans/i, { timeout: 8_000 })
    await panel.waitForFunction(() => (window as any).sampleDone)
    await panel.getByRole('button', { name: 'Finish dictation' }).click()
    await expect(panel.getByRole('textbox', { name: 'Odive message' })).toHaveValue(/fellow Americans.*country/i, { timeout: 90_000 })
    expect(await mock.requests()).toHaveLength(0)
  } finally {
    await app.close()
    mock.stop()
  }
})

test('Odive live voice captions, sends on pause, steers the running task and mutes', async () => {
  test.skip(process.platform !== 'win32', 'Windows live voice')
  const mock = await startMock([
    { when: { system_contains: 'Act mode', last_user_contains: 'leave it alone' }, reply: { kind: 'text', text: 'I stopped working on it.' } },
    { when: { system_contains: 'Act mode' }, reply: { kind: 'stall', ms: 90_000 } },
    { when: {}, reply: { kind: 'text', text: 'Voice check' } },
  ], { models: ['mock-coder', 'mock-voice'] })
  const app = await launch({ mockUrl: mock.url, settings: { odiveHotkey: '' } })
  try {
    await engineReady(app.page)
    const opened = app.app.waitForEvent('window')
    await app.page.getByRole('button', { name: 'Odive', exact: true }).click()
    const panel = await opened
    await engineReady(panel)
    await panel.getByRole('button', { name: 'Enable computer use' }).click()
    await panel.getByRole('button', { name: /^Odive model,/ }).click()
    await panel.getByRole('button', { name: /^mock-voice/ }).click()
    await expect(panel.getByRole('button', { name: /^Odive model,/ })).toHaveText('mock-voice')
    const sample = process.env.ODEX_SPEECH_TEST_WAV
    await panel.evaluate(async (encoded) => {
      const w = window as any
      const ctx = new AudioContext()
      const audio = encoded && await ctx.decodeAudioData(Uint8Array.from(atob(encoded), c => c.charCodeAt(0)).buffer)
      const output = ctx.createMediaStreamDestination()
      const realFinal = w.odex.transcribe
      const realPreview = w.odex.speechPreview
      const request = w.odex.request
      w.odex.request = (method: string, params: unknown) => {
        if (method === 'turn/start') w.submittedAt = performance.now()
        return request(method, params)
      }
      w.odex.speechPreview = (...args: unknown[]) => w.phrase
        ? Promise.resolve({ text: w.phrase }) : realPreview(...args)
      w.odex.transcribe = async (...args: unknown[]) => {
        w.finalStartedAt = performance.now()
        if (w.phrase === 'Discard this phrase') {
          return new Promise((resolve) => { w.releasePending = () => resolve('Discard this phrase') })
        }
        return w.phrase || await realFinal(...args)
      }
      w.speak = (phrase: string) => {
        w.phrase = phrase
        const source = phrase ? ctx.createOscillator() : ctx.createBufferSource()
        if (source instanceof AudioBufferSourceNode) source.buffer = audio as AudioBuffer
        source.connect(output)
        w.startedAt = performance.now()
        w.endedAt = 0
        source.onended = () => { w.endedAt = performance.now() }
        source.start()
        // Keep the quiet final consonant and some trailing room tone.
        source.stop(ctx.currentTime + (phrase ? 2.2 : 2.5))
      }
      navigator.mediaDevices.getUserMedia = async () => {
        await ctx.resume()
        w.stream = output.stream
        return output.stream
      }
    }, sample ? readFileSync(sample).toString('base64') : '')
    const live = panel.getByRole('button', { name: 'Start live voice' })
    const box = panel.getByRole('textbox', { name: 'Odive message' })
    await box.fill('Unsent text')
    await expect(live).toBeDisabled()
    await box.fill('')
    await live.click()
    await expect(panel.getByText('Listening', { exact: true })).toBeVisible()
    await panel.evaluate((phrase) => (window as any).speak(phrase), sample ? '' : 'Show the sidebar')
    await panel.waitForFunction(() => !!document.querySelector<HTMLTextAreaElement>('.odive-compose textarea')?.value)
    const first = await panel.evaluate(() => performance.now() - (window as any).startedAt)
    expect(await panel.evaluate(() => (window as any).endedAt)).toBe(0)
    expect(await mock.requests()).toHaveLength(0)
    // The last word of a rolling prediction can still be revised.
    await expect(box).toHaveValue(sample ? /and so,? my/i : /Show the sidebar/)
    if (process.env.ODEX_SHOTS) await panel.screenshot({ path: path.join(process.env.ODEX_SHOTS, 'odive-live.png') })
    await expect(panel.locator('.odive-request')).toHaveText(sample ? /fellow Americans/i : /Show the sidebar/)
    const { submitted, ended, finalStarted } = await panel.evaluate(() => ({
      submitted: (window as any).submittedAt, ended: (window as any).endedAt, finalStarted: (window as any).finalStartedAt,
    }))
    expect(ended).toBeGreaterThan(0)
    expect(submitted).toBeGreaterThan(ended)
    // The file includes quiet audio, so playback ending isn't the start
    // of the pause. Check the 350 ms speculative pass to 850 ms send gap.
    console.log(`First caption ${Math.round(first)} ms, final pass to submission ${Math.round(submitted - finalStarted)} ms`)
    expect(submitted - finalStarted).toBeGreaterThan(400)
    if (!sample) expect(submitted - ended).toBeGreaterThan(600)
    await expect(panel.getByText('Act · Working')).toBeVisible()
    await expect(panel.getByText('mock-voice', { exact: true })).toBeVisible()
    await expect.poll(async () => (await mock.requests()).find((r) => r.body?.tools?.length)?.body.model).toBe('mock-voice')
    expect(await panel.evaluate(() => {
      const state = (window as any).__odexStore.getState()
      return state.threads[state.selectedThreadId].thread.permissionMode
    })).toBe('full-access')
    await panel.evaluate(() => (window as any).speak('Actually, leave it alone'))
    await expect(panel.getByText('I stopped working on it.')).toBeVisible()
    expect(await panel.evaluate(() => {
      const state = (window as any).__odexStore.getState()
      const turns = state.threads[state.selectedThreadId].turns
      return turns.length === 1 && turns[0].items.some((item: any) => item.type === 'userMessage' && item.steer)
    })).toBe(true)
    await panel.evaluate(() => (window as any).speak('Discard this phrase'))
    await expect(box).toHaveValue('Discard this phrase')
    await panel.waitForFunction(() => !!(window as any).releasePending)
    await expect(panel.getByText('Transcribing…')).toBeVisible()
    await panel.getByRole('button', { name: 'Mute live voice' }).click()
    await panel.evaluate(() => (window as any).releasePending())
    await expect(live).toBeVisible()
    await expect(box).toHaveValue('')
    expect(await panel.evaluate(() => (window as any).stream.active)).toBe(false)
    await expect(panel.locator('.odive-request')).toHaveCount(2)
  } finally {
    await app.close()
    mock.stop()
  }
})

test('Odive sends each short greeting separately without replacing other names or farewells', async () => {
  const samples = process.env.ODEX_SPEECH_SAMPLES
  test.skip(process.platform !== 'win32' || !samples, 'Optional 16 kHz voice fixtures')
  const mock = await startMock([{ when: {}, reply: { kind: 'text', text: 'Received.' } }])
  const app = await launch({ mockUrl: mock.url, settings: { odiveHotkey: '' } })
  try {
    await engineReady(app.page)
    const opened = app.app.waitForEvent('window')
    await app.page.getByRole('button', { name: 'Odive', exact: true }).click()
    const panel = await opened
    await engineReady(panel)
    await panel.getByRole('button', { name: 'Enable computer use' }).click()
    await panel.evaluate(() => {
      const ctx = new AudioContext()
      const output = ctx.createMediaStreamDestination()
      navigator.mediaDevices.getUserMedia = async () => {
        await ctx.resume()
        return output.stream
      }
      ;(window as any).playSample = async (data: string) => {
        const source = ctx.createBufferSource()
        source.buffer = await ctx.decodeAudioData(Uint8Array.from(atob(data), c => c.charCodeAt(0)).buffer)
        source.connect(output)
        source.start()
      }
    })
    await panel.getByRole('button', { name: 'Start live voice' }).click()
    await expect(panel.getByText('Listening', { exact: true })).toBeVisible()
    const turns = panel.locator('.odive-request')
    const phrases = ['Hello Odex', 'Hi', 'Bye', 'Hello Rex']
    for (const [index, phrase] of phrases.entries()) {
      const audio = readFileSync(path.join(samples!, 'clips', 'David-' + phrase + '.wav'))
      await panel.evaluate((data) => (window as any).playSample(data), audio.toString('base64'))
      await expect(turns).toHaveCount(index + 1)
      await expect(turns.last()).toHaveText(new RegExp('^' + phrase.replace(' ', ',? ') + '[.!?]?$', 'i'))
      await expect(panel.locator('.markdown')).toHaveCount(index + 1)
    }
    if (process.env.ODEX_SHOTS) await panel.screenshot({ path: path.join(process.env.ODEX_SHOTS, 'odive-greetings.png') })
    console.log('Live transcripts', await turns.allTextContents())
    await panel.getByRole('button', { name: 'Mute live voice' }).click()
    await panel.getByRole('button', { name: 'Computer use settings' }).click()
    const language = app.page.getByRole('combobox', { name: 'Spoken language' })
    await expect(language).toHaveValue('auto')
    await expect(language.locator('option')).toHaveCount(33)
    await language.selectOption('fr-CA')
    await expect.poll(() => panel.evaluate(() => (window as any).__odexStore.getState().settings.speechLanguage)).toBe('fr-CA')
    const gpu = app.page.getByRole('switch', { name: 'Use GPU for voice' })
    await expect(gpu).toBeChecked()
    await gpu.click()
    await expect.poll(() => panel.evaluate(() => (window as any).__odexStore.getState().settings.speechGpu)).toBe(false)
  } finally {
    await app.close()
    mock.stop()
  }
})

test('Nemotron recognizes multilingual clips and can use CPU only', async () => {
  const samples = process.env.ODEX_SPEECH_SAMPLES
  test.skip(process.platform !== 'win32' || !samples, 'Optional MINDS-14 fixtures')
  const mock = await startMock([])
  const app = await launch({ mockUrl: mock.url, settings: { odiveHotkey: '' } })
  try {
    await engineReady(app.page)
    const languages = [
      ['fr-FR', /changer mon adresse/i], ['es-ES', /transferencia bancaria/i], ['de-DE', /Konto einzahlen/i],
      ['zh-CN', /银行|銀行/], ['ko-KR', /금액/],
    ] as const
    for (const [locale, phrase] of languages) {
      const audio = readFileSync(path.join(samples!, 'langs', locale + '.wav'))
      const pcm = audio.subarray(audio.indexOf('data') + 8).toString('base64')
      const result = await app.page.evaluate(async ({ pcm, locale }) => {
        const api = (window as any).odex
        const auto = await api.transcribe(pcm, false, 'auto')
        const fixed = await api.transcribe(pcm, false, locale)
        return { auto, fixed }
      }, { pcm, locale })
      console.log(locale, result.auto, result.fixed)
      expect.soft(result.auto).toMatch(phrase)
      expect.soft(result.fixed).toMatch(phrase)
    }
    const fallback = await app.page.evaluate(async () => {
      const api = (window as any).odex
      await api.settings.set({ speechGpu: false })
      return api.speechPreview(btoa('\0'.repeat(16_000)), false, 'auto', 'fallback', 0)
    })
    expect(fallback).toMatchObject({ text: '', device: 'cpu' })
    expect(await mock.requests()).toHaveLength(0)
  } finally {
    await app.close()
    mock.stop()
  }
})

test('Odive discards an early recognition on a short pause and handles spoken Stop locally', async () => {
  test.skip(process.platform !== 'win32', 'Windows live voice')
  const mock = await startMock([
    { when: { system_contains: 'Guide mode' }, reply: { kind: 'stall', ms: 90_000 } },
    { when: {}, reply: { kind: 'text', text: 'Voice check' } },
  ])
  const app = await launch({ mockUrl: mock.url, settings: { odiveHotkey: '' } })
  try {
    await engineReady(app.page)
    const opened = app.app.waitForEvent('window')
    await app.page.getByRole('button', { name: 'Odive', exact: true }).click()
    const panel = await opened
    await engineReady(panel)
    await panel.getByRole('button', { name: 'Enable computer use' }).click()
    const box = panel.getByRole('textbox', { name: 'Odive message' })
    await panel.getByRole('button', { name: 'Guide', exact: true }).click()
    await box.fill('Keep working')
    await box.press('Enter')
    await expect(panel.getByText('Working', { exact: true })).toBeVisible()
    await panel.evaluate(() => {
      const w = window as any
      const ctx = new AudioContext()
      const output = ctx.createMediaStreamDestination()
      navigator.mediaDevices.getUserMedia = async () => {
        await ctx.resume()
        w.stream = output.stream
        return output.stream
      }
      w.passes = 0
      w.odex.speechPreview = async () => ({ language: 'en', text: 'A provisional caption' })
      w.odex.transcribe = async () => ++w.passes === 1 ? 'This should never be sent' : 'Stop.'
      w.play = () => {
        const now = ctx.currentTime
        // A 550 ms gap starts a speculative decode but is too short to send.
        for (const offset of [0, 1.65]) {
          const tone = ctx.createOscillator()
          tone.connect(output)
          tone.start(now + offset)
          tone.stop(now + offset + 1.1)
        }
      }
    })
    await panel.getByRole('button', { name: 'Start live voice' }).click()
    await expect(panel.getByText('Listening', { exact: true })).toBeVisible()
    await panel.evaluate(() => (window as any).play())
    await expect(box).toHaveValue('A provisional caption')
    await expect(panel.getByText('Task stopped')).toBeVisible()
    await expect(panel.getByRole('button', { name: 'Start live voice' })).toBeVisible()
    expect(await panel.evaluate(() => [(window as any).passes, (window as any).stream.active])).toEqual([2, false])
    await expect(panel.locator('.odive-request')).toHaveCount(1)
    expect(JSON.stringify(await mock.requests())).not.toContain('This should never be sent')
  } finally {
    await app.close()
    mock.stop()
  }
})

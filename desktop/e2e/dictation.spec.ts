import { test, expect } from '@playwright/test'
import { engineReady, launch, startMock } from './harness'

test('dictation adds editable text, releases the mic, and never sends the message', async () => {
  test.skip(process.platform !== 'win32', 'Windows local speech')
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

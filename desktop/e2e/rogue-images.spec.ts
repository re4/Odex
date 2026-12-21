import { expect, test } from '@playwright/test'
import { addProject, engineReady, launch, startMock } from './harness'

test('pasting an oversized screenshot fits the Rogue upload and the next turn', async () => {
  const mock = await startMock([
    { when: { last_user_contains: 'Inspect the screenshot' }, reply: { kind: 'text', text: 'Screenshot received.' } },
    { when: { last_user_contains: 'Check it again' }, reply: { kind: 'text', text: 'Still visible.' } },
    { when: {}, reply: { kind: 'text', text: 'Image test' } },
  ], { models: ['mock-qwen3-vl'] })
  const app = await launch({ config: [
    '[model_providers.rogue-account]',
    'name = "Mock Rogue"',
    `base_url = "${mock.url}/v1"`,
    '[roles]',
    'main = "rogue-account:mock-qwen3-vl"',
    '[features]',
    'follow_up_suggestions = false',
  ].join('\n') })
  try {
    const { page } = app
    await engineReady(page)
    await addProject(page, app.project)
    await page.getByRole('button', { name: 'No project', exact: true }).click()
    await page.getByRole('menuitem', { name: /^project/ }).click()
    const box = page.getByRole('textbox', { name: 'Message' })
    const bytes = await box.evaluate(async el => {
      const canvas = document.createElement('canvas')
      canvas.width = 2304
      canvas.height = 400
      const ctx = canvas.getContext('2d')!
      const pixels = ctx.createImageData(canvas.width, canvas.height)
      let x = 7
      for (let i = 0; i < pixels.data.length; i++) {
        x ^= x << 13
        x ^= x >>> 17
        x ^= x << 5
        pixels.data[i] = i % 4 === 3 ? 255 : x & 255
      }
      ctx.putImageData(pixels, 0, 0)
      const blob = await new Promise<Blob>(resolve => canvas.toBlob(b => resolve(b!), 'image/png'))
      const clipboardData = new DataTransfer()
      clipboardData.items.add(new File([blob], 'screenshot.png', { type: blob.type }))
      el.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData }))
      return blob.size
    })
    expect(bytes).toBeGreaterThan(2 * 1024 * 1024)
    await expect(page.locator('.composer-attachments .attachment')).toHaveCount(1)
    await box.fill('Inspect the screenshot')
    await box.press('Enter')
    await expect(page.getByText('Screenshot received.', { exact: true })).toBeVisible()
    await box.fill('Check it again')
    await box.press('Enter')
    await expect(page.getByText('Still visible.', { exact: true })).toBeVisible()
    await expect(page.locator('.error-box')).toHaveCount(0)
    const images = (await mock.requests())
      .flatMap(r => r.body.messages ?? [])
      .flatMap(m => Array.isArray(m.content) ? m.content : [])
      .filter(p => p.type === 'image_url').map(p => p.image_url.url as string)
    expect(images.length).toBeGreaterThanOrEqual(2)
    expect(new Set(images).size).toBe(1)
    expect(images[0].startsWith('data:image/jpeg;base64,')).toBe(true)
    const uploaded = Buffer.from(images[0].split(',')[1], 'base64')
    expect(uploaded.length).toBeGreaterThan(0)
    expect(uploaded.length).toBeLessThanOrEqual(2 * 1024 * 1024)
  } finally {
    await app.close()
    mock.stop()
  }
})

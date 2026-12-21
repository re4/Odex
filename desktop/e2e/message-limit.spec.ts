import { test, expect } from '@playwright/test'
import { addProject, engineReady, launch, startMock } from './harness'

test('a gateway message cap recovers in the same chat without a Continue prompt', async () => {
  const atLimit = { system_contains: 'You are Odex', last_user_contains: 'finish my task' }
  const mock = await startMock([
    { when: atLimit, times: 1, reply: { kind: 'error', status: 400, body: 'Provide between 1 and 6 chat messages.' } },
    { when: atLimit, reply: { kind: 'text', text: 'Recovered the task.' } },
    ...[1, 2, 3].map(i => ({
      when: { system_contains: 'You are Odex', last_user_contains: `step ${i}` },
      reply: { kind: 'text', text: `Finished ${i}.` },
    })),
    { when: {}, reply: { kind: 'text', text: 'Message limit test' } },
  ])
  const app = await launch({ mockUrl: mock.url })
  try {
    const { page } = app
    await engineReady(page)
    await addProject(page, app.project)
    await page.getByRole('button', { name: 'No project', exact: true }).click()
    await page.getByRole('menuitem', { name: /^project/ }).click()
    const box = page.getByRole('textbox', { name: 'Message' })
    for (const i of [1, 2, 3]) {
      await box.fill(`step ${i}`)
      await box.press('Enter')
      await expect(page.getByText(`Finished ${i}.`, { exact: true })).toBeVisible()
    }
    await box.fill('finish my task')
    await box.press('Enter')
    await expect(page.getByText('Recovered the task.', { exact: true })).toBeVisible()
    await expect(page.getByText(/context compacted .*summary #1/)).toBeVisible()
    await expect(page.getByText('Continue.', { exact: true })).toHaveCount(0)
    await expect(page.locator('.error-box')).toHaveCount(0)
    const calls = (await mock.requests()).map(r => r.body.messages)
      .filter(m => m?.at(-1)?.content === 'finish my task')
    expect(calls).toHaveLength(2)
    expect(calls[0].length).toBeGreaterThan(6)
    expect(calls[1].length).toBeLessThanOrEqual(6)
  } finally {
    await app.close()
    mock.stop()
  }
})

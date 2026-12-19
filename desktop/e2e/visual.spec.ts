import { test, expect } from '@playwright/test'
import { addProject, engineReady, launch, startMock } from './harness'

// Baselines are recorded on Windows (the primary platform); fonts differ elsewhere.
test.skip(process.platform !== 'win32', 'visual baselines exist for Windows only')

const RULES = [
  {
    when: { last_role: 'user', last_user_contains: 'visual' },
    reply: { kind: 'tool_calls', text: 'Let me look at the code first.', calls: [{ name: 'read_file', arguments: { path: 'main.py' } }] },
  },
  {
    when: { last_role: 'tool', tool_results_since_user: 1 },
    reply: { kind: 'tool_calls', calls: [{ name: 'edit_file', arguments: { path: 'main.py', old_string: 'return a + b', new_string: 'return int(a) + int(b)' } }] },
  },
  {
    when: { last_role: 'tool' },
    reply: { kind: 'text', text: 'I updated `add` in **main.py** to coerce its inputs:\n\n```python\ndef add(a, b):\n    return int(a) + int(b)\n```\n\n- Strings like `"2"` now work\n- Behaviour for ints is unchanged' },
  },
  { when: {}, reply: { kind: 'text', text: 'Untitled' } },
]

test('a narrow window keeps the composer and panel controls reachable', async () => {
  const mock = await startMock(RULES)
  const L = await launch({ mockUrl: mock.url })
  try {
    const { page } = L
    await engineReady(page)
    await addProject(page, L.project)
    await page.setViewportSize({ width: 520, height: 400 })
    await page.getByRole('button', { name: 'No project', exact: true }).click()
    await page.getByRole('menuitem', { name: /^project/ }).click()
    const box = page.getByRole('textbox', { name: 'Message' })
    await box.fill('Keep my draft')
    await expect(page.getByRole('button', { name: 'Send', exact: true })).toBeInViewport({ ratio: 1 })
    await expect(page.locator('[data-chip="permission"]')).toBeInViewport({ ratio: 1 })
    await page.getByRole('button', { name: 'Toggle side panel' }).click()
    const side = page.getByLabel('Side panel', { exact: true })
    await expect(side).toBeInViewport({ ratio: 1 })
    await page.getByRole('button', { name: 'Toggle side panel' }).click()
    await page.getByRole('button', { name: 'Toggle sidebar' }).click()
    await expect(box).toHaveValue('Keep my draft')
    await expect(page.locator('[data-chip="project"]')).toBeInViewport({ ratio: 1 })
  } finally {
    await L.close()
    mock.stop()
  }
})

for (const theme of ['light', 'dark'] as const) {
  test(`home and thread look right (${theme})`, async () => {
    const mock = await startMock(RULES)
    const L = await launch({ mockUrl: mock.url, theme })
    try {
      const { page } = L
      await engineReady(page)
      await addProject(page, L.project)
      await page.getByRole('button', { name: 'No project', exact: true }).click()
      await page.getByRole('menuitem', { name: /^project/ }).click()
      await expect(page.locator('.current-branch')).toHaveText('main')
      expect(await page.locator('.home').evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true)
      await page.mouse.move(0, 0)
      await expect(page).toHaveScreenshot(`home-${theme}.png`, { mask: [page.locator('.ctx-ring')] })

      const box = page.getByRole('textbox', { name: 'Message' })
      await box.fill('Make add() accept strings (visual)')
      await box.press('Enter')
      await expect(page.getByText('Behaviour for ints is unchanged')).toBeVisible()
      await page.mouse.move(0, 0)
      await page.waitForTimeout(300)
      await expect(page).toHaveScreenshot(`thread-${theme}.png`, {
        // timings, relative times and titles vary run to run
        mask: [page.locator('.thread-row .when'), page.locator('.thread-header .name'), page.locator('.thread-row .ellipsis'), page.getByText(/^\d+(\.\d+)?m?s$/)],
      })
      await page.getByRole('button', { name: 'New thread', exact: true }).click()
      await box.fill('Keep my draft')
      await page.getByRole('button', { name: 'Toggle light and dark mode' }).click()
      await expect(page.locator('html')).toHaveAttribute('data-theme', theme === 'light' ? 'dark' : 'light')
      await expect(box).toHaveValue('Keep my draft')
      await page.getByRole('button', { name: 'Recent threads' }).click()
      await page.getByRole('menuitem').first().click()
      await expect(page.getByText('Behaviour for ints is unchanged')).toBeVisible()
    } finally {
      await L.close()
      mock.stop()
    }
  })
}

import { test, expect } from '@playwright/test'
import { addProject, engineReady, launch, startMock } from './harness'

test('structured tasks retain the raw command, output and runtime label', async () => {
  const mock = await startMock([
    { when: { last_role: 'user', system_contains: 'You are Odex' }, reply: { kind: 'tool_calls', calls: [
      { name: 'project_tools', arguments: {} },
      { name: 'run_task', arguments: { task: 'node', args: ['--version'] } },
    ] } },
    { when: { last_role: 'tool' }, reply: { kind: 'text', text: 'Finished checking runtimes.' } },
    { when: {}, reply: { kind: 'text', text: 'Project tools' } },
  ])
  const app = await launch({ mockUrl: mock.url })
  try {
    const { page } = app
    await engineReady(page)
    await addProject(page, app.project)
    await page.getByRole('button', { name: 'No project', exact: true }).click()
    await page.getByRole('menuitem', { name: /^project/ }).click()
    const box = page.getByRole('textbox', { name: 'Message' })
    await box.fill('check node version')
    await box.press('Enter')
    await expect(page.getByText('Finished checking runtimes.')).toBeVisible()
    const node = page.getByRole('button', { name: /Ran Node\.js · --version/ })
    await expect(node).toContainText('exit 0')
    if (await node.getAttribute('aria-expanded') !== 'true') await node.click()
    await expect(page.locator('.raw-command')).toHaveText(/node(\.exe)?'? --version$/)
    await expect(page.locator('.cell-body pre').filter({ hasText: /^v\d+\./ })).toBeVisible()
    await node.click()

    // Simulate a versioned launcher without requiring a particular Python installation.
    const raw = "& 'C:\\Windows\\py.exe' -3.13"
    await page.evaluate((command) => {
      const store = (window as any).__odexStore.getState()
      const threadId = store.selectedThreadId
      const turnId = store.threads[threadId].turns.at(-1).id
      store.applyNotification('item/started', { threadId, turnId, item: {
        id: 'python', type: 'commandExecution', command, cwd: '', status: 'inProgress', output: '', sandboxed: true,
      } })
    }, raw)
    const python = page.getByRole('button', { name: /Running Python 3\.13/ })
    await expect(python).toBeVisible()
    await expect(page.locator('.raw-command')).toHaveText(raw)
    await python.press('Enter')
    await expect(page.locator('.raw-command')).toHaveCount(0)
  } finally {
    await app.close()
    mock.stop()
  }
})

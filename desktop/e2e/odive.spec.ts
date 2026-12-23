import { expect, test, type Page } from '@playwright/test'
import path from 'node:path'
import { closeWindow, engineReady, host, launch, startMock } from './harness'

const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true })
const shots = process.env.ODEX_SHOTS
async function shoot(page: Page, name: string) {
  if (!shots) return
  await page.waitForTimeout(200)
  await page.screenshot({ path: path.join(shots, `odive-${name}.png`) })
}

test('Odive opens once, asks for access, guides, takes corrections and stops only its own session', async () => {
  test.skip(process.platform !== 'win32', 'Windows desktop harness')
  const mock = await startMock([
    // Adjacent user messages share one prompt, so match the correction before the original.
    { when: { system_contains: 'Act mode', last_user_contains: 'just explain' }, reply: { kind: 'text', text: 'You can change it under **Appearance**.' } },
    { when: { system_contains: 'You are Odive', last_user_contains: 'keep working' }, reply: { kind: 'stall', ms: 90000 } },
    { when: { system_contains: 'Guide mode' }, reply: { kind: 'text', text: 'Open **Settings** and choose **Appearance**.' } },
    { when: {}, reply: { kind: 'text', text: 'Appearance' } },
  ])
  const app = await launch({ mockUrl: mock.url, settings: { odiveHotkey: '' } })
  const { page } = app
  try {
    await engineReady(page)
    const main = page.getByRole('textbox', { name: 'Message', exact: true })
    await main.fill('Keep my project draft')
    const opened = app.app.waitForEvent('window')
    await button(page, 'Odive').click()
    const panel = await opened
    await engineReady(panel)
    expect(panel.url()).toContain('odive=1')
    const windows = async () => (await host<Array<{ label: string; alwaysOnTop: boolean; height: number }>>(page, 'windows')).filter((w) => w.label === 'odive')
    await expect(button(panel, 'Enable computer use')).toBeVisible()
    await shoot(panel, 'setup')
    await button(panel, 'Enable computer use').click()
    const box = panel.getByRole('textbox', { name: 'Odive message' })
    await expect(box).toBeVisible()
    await expect(button(panel, 'Dictate message')).toBeVisible()
    await expect(button(panel, 'Act')).toHaveAttribute('aria-pressed', 'true')
    await expect(panel.getByText('Full access', { exact: true })).toBeVisible()
    await button(page, 'Odive').click()
    expect(await windows()).toMatchObject([{ alwaysOnTop: true }])
    await expect.poll(async () => (await windows())[0].height).toBeLessThan(170)
    await shoot(panel, 'ready')
    await button(panel, 'Guide').click()
    await expect(button(panel, 'Guide')).toHaveAttribute('aria-pressed', 'true')
    await box.fill('Where is dark mode?')
    await box.press('Enter')
    await expect(panel.locator('.markdown')).toHaveText('Open Settings and choose Appearance.')
    const id: string = await panel.evaluate(() => (window as any).__odexStore.getState().selectedThreadId)
    const read = () => page.evaluate(async (id) => (window as any).odex.request('thread/read', { threadId: id }), id)
    await expect.poll(async () => (await read()).thread).toMatchObject({ kind: 'odive', permissionMode: 'read-only', status: 'idle' })
    await shoot(panel, 'guide')
    await button(panel, 'Hide conversation').click()
    await expect(panel.locator('.markdown')).toHaveCount(0)
    await button(panel, 'Act').click()
    const stall = async () => {
      await box.fill('keep working')
      await box.press('Enter')
      await expect(button(panel, 'Stop')).toBeVisible()
      await expect.poll(async () => (await read()).thread.status).toBe('running')
    }
    await stall()
    await panel.evaluate(() => (window as any).odex.settings.set({ theme: 'dark' }))
    await expect(panel.locator('html')).toHaveAttribute('data-theme', 'dark')
    await shoot(panel, 'working')
    await box.fill('Actually, just explain')
    await button(panel, 'Steer Odive').click()
    await expect(panel.getByText('You can change it under Appearance.')).toBeVisible()
    await expect.poll(async () => (await read()).turns.at(-1).status).toBe('completed')
    const result = await read()
    expect(result.thread.permissionMode).toBe('full-access')
    expect(result.turns).toHaveLength(2)
    expect(result.turns[1].items.some((i: any) => i.type === 'userMessage' && i.steer)).toBe(true)
    await stall()
    await button(panel, 'Stop').click()
    await expect.poll(async () => (await read()).turns.at(-1).status).toBe('interrupted')
    await expect(main).toHaveValue('Keep my project draft')
    await page.evaluate(() => (window as any).odex.app.killSwitch(true))
    await expect(panel.getByText('Computer use is stopped')).toBeVisible()
    await expect(box).toHaveCount(0)
    await page.evaluate(() => (window as any).odex.app.killSwitch(false))
    await expect(box).toBeVisible()
    await stall()
    await closeWindow(panel)
    await expect.poll(async () => (await read()).turns.at(-1).status).toBe('interrupted')
    expect(await windows()).toHaveLength(0)
  } finally {
    await app.close()
    mock.stop()
  }
})

test('Odive chooses a model for current and future tasks independently of the main model', async () => {
  const main = 'muse-glimmer-1.5-30b'
  const other = 'qwen4-35b-a3b'
  const mock = await startMock([{ when: {}, reply: { kind: 'text', text: 'Ready to help.' } }], { models: [main, other] })
  const app = await launch({
    settings: { odiveHotkey: '', theme: 'dark' },
    config: `[model_providers.mock]
name = "Local test"
base_url = "${mock.url}/v1"
[roles]
main = "mock:${main}"
[computer_use]
enabled = true
[features]
follow_up_suggestions = false`,
  })
  const open = async () => {
    const opened = app.app.waitForEvent('window')
    await button(app.page, 'Odive').click()
    const panel = await opened
    await engineReady(panel)
    return panel
  }
  try {
    await engineReady(app.page)
    let panel = await open()
    const picker = () => panel.getByRole('button', { name: /^Odive model,/ })
    const option = () => panel.getByRole('button', { name: new RegExp('^' + other) })
    const box = () => panel.getByRole('textbox', { name: 'Odive message' })
    const send = async (message: string, model: string) => {
      await box().fill(message)
      await box().press('Enter')
      await expect.poll(async () => (await mock.requests()).find((r) =>
        r.body?.tools?.some((t: any) => t.function.name === 'window') && JSON.stringify(r.body.messages).includes(message)
      )?.body.model).toBe(model)
      await expect(button(panel, 'Stop')).toHaveCount(0)
    }
    await expect(picker()).toHaveText(main)
    await shoot(panel, 'model-ready')
    await panel.keyboard.press('Control+Shift+m')
    await expect(option()).toBeVisible()
    await panel.keyboard.press('Escape')
    await expect(option()).toHaveCount(0)
    await box().fill('Keep this draft')
    await picker().click()
    await expect(option()).toBeVisible()
    await shoot(panel, 'model-list')
    await option().click()
    await expect(picker()).toHaveText(other)
    await expect(box()).toHaveValue('Keep this draft')
    await send('Use my selection', other)
    const id = await panel.evaluate(() => (window as any).__odexStore.getState().selectedThreadId)
    await picker().click()
    await panel.getByRole('button', { name: /^Use Odex default/ }).click()
    await expect(picker()).toHaveText(main)
    await send('Follow the default', main)
    expect(await panel.evaluate(() => (window as any).__odexStore.getState().selectedThreadId)).toBe(id)
    await picker().click()
    await option().click()
    await expect(picker()).toHaveText(other)
    await button(panel, 'New Odive task').click()
    await expect(picker()).toHaveText(other)
    await closeWindow(panel)
    panel = await open()
    await expect(picker()).toHaveText(other)
    await send('After reopening', other)
    expect(await app.page.evaluate(() => (window as any).__odexStore.getState().defaultModel)).toBe('mock:' + main)
    await app.page.evaluate((key) => (window as any).odex.request('model/remove', { key }), 'mock:' + other)
    await expect(panel.getByRole('alert')).toContainText('unavailable')
    await expect(button(panel, 'Start live voice')).toBeDisabled()
    await box().fill('Do not send automatically')
    await expect(button(panel, 'Send to Odive')).toBeDisabled()
    await picker().click()
    await panel.getByRole('button', { name: /^Use Odex default/ }).click()
    await expect(button(panel, 'Send to Odive')).toBeEnabled()
    await expect(picker()).toHaveText(main)
    await picker().click()
    await button(panel, 'Models & endpoints').click()
    await expect(app.page.getByRole('heading', { name: 'Models & Endpoints', exact: true })).toBeVisible()
  } finally {
    await app.close()
    mock.stop()
  }
})

test('Odive searches longer model lists and follows changes to the default when unpinned', async () => {
  const models = ['mock-coder', ...Array.from({ length: 8 }, (_, i) => 'desktop-model-' + i)]
  const mock = await startMock([], { models })
  const app = await launch({ mockUrl: mock.url, settings: { odiveHotkey: '', odiveModel: 'mock:removed' } })
  try {
    await engineReady(app.page)
    const opened = app.app.waitForEvent('window')
    await button(app.page, 'Odive').click()
    const panel = await opened
    await engineReady(panel)
    await button(panel, 'Enable computer use').click()
    const picker = panel.getByRole('button', { name: /^Odive model,/ })
    await expect(picker).toHaveText('Unavailable')
    await picker.click()
    const search = panel.getByRole('searchbox', { name: 'Search models' })
    await expect(search).toBeFocused()
    await shoot(panel, 'model-search')
    await search.fill('unknown')
    await expect(panel.getByText('No matching models.')).toBeVisible()
    await search.fill('MODEL-7')
    await panel.getByRole('button', { name: /^desktop-model-7/ }).click()
    await expect(picker).toHaveText('desktop-model-7')
    const setDefault = (value: string) => app.page.evaluate((model) =>
      (window as any).odex.request('config/write', { edits: [{ keyPath: 'roles.main', value: model }] }), value)
    await setDefault('mock:desktop-model-2')
    await expect(picker).toHaveText('desktop-model-7')
    await picker.click()
    await panel.getByRole('button', { name: /^Use Odex default/ }).click()
    await expect(picker).toHaveText('desktop-model-2')
    await setDefault('mock:mock-coder')
    await expect(picker).toHaveText('mock-coder')
    expect(await mock.requests()).toHaveLength(0)
  } finally {
    await app.close()
    mock.stop()
  }
})

test('Odive controls the test window by default and keeps approvals available when opted out', async () => {
  test.skip(process.platform !== 'win32', 'Windows desktop harness')
  // Focus and restore only a window owned by this isolated test process.
  const settings = { odiveHotkey: '', quickChatHotkey: '', killSwitchHotkey: '' }
  const fixture = await launch({ mockUrl: 'http://127.0.0.1:1', settings })
  try {
    await engineReady(fixture.page)
    const handle: string | undefined = await fixture.page.evaluate(async (pid) => {
      const { windows } = await (window as any).odex.request('computerUse/windows', {})
      return windows.find((w: any) => w.pid === pid && !w.minimized)?.handle
    }, fixture.app.process.pid)
    expect(handle).toMatch(/^\d+$/)
    const mock = await startMock([
      { when: { system_contains: 'You are Odive', last_user_contains: 'leave it alone' }, reply: { kind: 'text', text: 'I left the window alone.' } },
      { when: { system_contains: 'Guide mode', last_role: 'user' }, reply: { kind: 'tool_calls', calls: [
        { name: 'screenshot', arguments: { window: handle } },
        { name: 'point', arguments: { x: 85, y: 105, label: 'Sidebar' } },
      ] } },
      { when: { system_contains: 'Act mode', last_role: 'user', last_user_contains: 'Restore' }, reply: { kind: 'tool_calls', calls: [
        { name: 'window', arguments: { op: 'restore', window: handle } },
      ] } },
      { when: { system_contains: 'Act mode', last_role: 'user' }, reply: { kind: 'tool_calls', calls: [
        { name: 'window', arguments: { op: 'focus', window: handle } },
      ] } },
      { when: { system_contains: 'Guide mode', last_role: 'tool' }, reply: { kind: 'text', text: 'Look at the marker.' } },
      { when: {}, reply: { kind: 'text', text: 'Test window' } },
    ])
    const app = await launch({ mockUrl: mock.url, settings })
    try {
      await engineReady(app.page)
      const opened = app.app.waitForEvent('window')
      await button(app.page, 'Odive').click()
      const panel = await opened
      await engineReady(panel)
      await button(panel, 'Enable computer use').click()
      await app.page.evaluate(() => (window as any).odex.win.minimize())
      const box = panel.getByRole('textbox', { name: 'Odive message' })
      const approval = panel.getByRole('alertdialog')
      await expect(button(panel, 'Act')).toHaveAttribute('aria-pressed', 'true')
      await box.fill('Focus the test window')
      await box.press('Enter')
      await expect(panel.locator('.odive-step pre')).toHaveText('Window focus done.')
      await expect(button(panel, 'Stop')).toHaveCount(0)
      await expect(approval).toHaveCount(0)
      await shoot(panel, 'full-access')
      const permissions = await panel.evaluate(async () => {
        const state = (window as any).__odexStore.getState()
        const api = (window as any).odex
        const task = state.threads[state.selectedThreadId].thread
        const fork = await api.request('thread/fork', { threadId: task.id })
        const normal = await api.request('thread/start', {})
        return [task.permissionMode, fork.thread.permissionMode, normal.thread.permissionMode]
      })
      expect(permissions).toEqual(['full-access', 'auto', 'auto'])
      const setAllowedApps = (apps: string[]) => app.page.evaluate((value) =>
        (window as any).odex.request('config/write', { edits: [{ keyPath: 'computer_use.allowed_apps', value }] }), apps)
      await setAllowedApps(['other-test-app.exe'])
      await box.fill('Focus the test window again')
      await box.press('Enter')
      await expect.poll(async () => JSON.stringify(await mock.requests())).toContain('outside the configured Allowed apps list')
      await expect(button(panel, 'Stop')).toHaveCount(0)
      await expect(approval).toHaveCount(0)
      await setAllowedApps([])
      await button(panel, 'Guide').click()
      await button(panel, 'New Odive task').click()
      await expect(button(panel, 'Act')).toHaveAttribute('aria-pressed', 'true')
      await button(panel, 'Computer use settings').click()
      const fullAccess = app.page.getByRole('switch', { name: 'Full access for Odive' })
      await expect(fullAccess).toBeChecked()
      await fullAccess.click()
      await expect.poll(() => app.page.evaluate(async () =>
        (await (window as any).odex.request('computerUse/status', {})).odiveFullAccess)).toBe(false)
      await app.page.evaluate(() => (window as any).odex.win.odive())
      await expect(button(panel, 'Guide')).toHaveAttribute('aria-pressed', 'true')
      await app.page.evaluate(() => (window as any).odex.win.minimize())
      const requestCount = (await mock.requests()).length
      // Limit the picker to the fixture, including on machines with other Odex windows.
      await panel.evaluate((target) => {
        const api = (window as any).odex
        const request = api.request
        api.request = async (method: string, params: any) => {
          if (method === 'appshot/capture' && params.handle !== target) throw new Error('Wrong test window')
          const reply = await request(method, params)
          if (method !== 'computerUse/windows') return reply
          return { windows: reply.windows.filter((w: any) => w.handle === target) }
        }
      }, handle)
      await button(panel, 'Attach window snapshot').click()
      await panel.locator('.odive-window').click()
      await expect(panel.getByAltText('Attached window preview')).toBeVisible()
      await button(panel, 'Remove window snapshot').click()
      expect(await mock.requests()).toHaveLength(requestCount)
      await box.fill('Show me the sidebar')
      await box.press('Enter')
      await expect(approval).toBeVisible()
      await shoot(panel, 'approval')
      await approval.getByRole('button', { name: /Allow viewing .* this session/ }).click()
      await expect(panel.locator('.odive-point img')).toBeVisible()
      await expect(panel.locator('.odive-point figcaption')).toHaveText('Sidebar')
      await expect(panel.getByText('Look at the marker.')).toBeVisible()
      const livePoint = await panel.evaluate(() => {
        const state = (window as any).__odexStore.getState()
        return state.threads[state.selectedThreadId].turns[0].items.find((i: any) => i.action === 'point').arguments.screenX
      })
      if (typeof livePoint === 'number') {
        await expect.poll(() => app.app.windows().some((w) => w.url().includes('odive-marker.html'))).toBe(true)
      }
      await shoot(panel, 'point')
      await button(panel, 'Act').click()
      await box.fill('Focus the test window')
      await box.press('Enter')
      await expect(approval).toBeVisible()
      await expect(box).toBeFocused()
      await box.fill('Actually, leave it alone')
      await button(panel, 'Steer Odive').click()
      await expect(approval).toHaveCount(0)
      await expect(panel.getByText('I left the window alone.')).toBeVisible()
      await expect(button(panel, 'Stop')).toHaveCount(0)
      await expect(panel.locator('.odive-step')).toHaveCount(1)

      const minimized = () => panel.evaluate(async () => {
        const { windows } = await (window as any).odex.request('computerUse/windows', {})
        return windows[0]?.minimized
      })
      await fixture.page.evaluate(() => (window as any).odex.win.minimize())
      await expect.poll(minimized).toBe(true)
      await box.fill('Restore the test window')
      await box.press('Enter')
      await expect(approval).toContainText('restore')
      expect(await minimized()).toBe(true)
      await button(panel, 'Approve').click()
      await expect.poll(minimized).toBe(false)
      await expect(panel.locator('.odive-step')).toHaveCount(2)
      await expect(button(panel, 'Stop')).toHaveCount(0)
      await button(panel, 'New Odive task').click()
      await expect(button(panel, 'Guide')).toHaveAttribute('aria-pressed', 'true')
      await expect(panel.getByRole('log')).toHaveCount(0)
    } finally {
      await app.close()
      mock.stop()
    }
  } finally {
    await fixture.close()
  }
})

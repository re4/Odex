import { expect, test, type Page } from '@playwright/test'
import fs from 'node:fs'
import path from 'node:path'
import { addProject, engineReady, launch, startMock } from './harness'

const select = (page: Page, id: string | null) => page.evaluate(id => (window as any).__odexStore.getState().selectThread(id), id)
const createChat = (page: Page, projectId: string) => page.evaluate(async projectId => {
  const { thread } = await (window as any).odex.request('thread/start', { projectId })
  return thread.id as string
}, projectId)

test('project drafts, terminals, file tabs and sibling chats have separate owners', async () => {
  const mock = await startMock([])
  const app = await launch({ mockUrl: mock.url })
  const { page } = app
  const project = (id: string | null) => page.evaluate(id => (window as any).__odexStore.getState().setUi({ newThreadProjectId: id }), id)
  const terminals = () => page.evaluate(async () => (await (window as any).odex.terminals.list()).map((t: any) => t.id))
  const open = (cwd: string) => page.evaluate(async cwd => {
    const w = window as any
    return (await w.odex.terminals.create({ cwd, threadId: w.__odexStore.getState().selectedThreadId })).id as string
  }, cwd)
  const message = page.getByRole('textbox', { name: 'Message', exact: true })
  try {
    await engineReady(page)
    const a = await addProject(page, app.project)
    const folder = path.join(app.project, '..', 'another')
    fs.mkdirSync(folder)
    const b = await addProject(page, folder)
    await project(a)
    await message.fill('Private draft for project A')
    await page.evaluate(() => (window as any).__odexStore.getState().patchHome({
      permission: 'read-only', plan: true, attachments: [{ id: 'sample', label: 'sample.txt', input: { type: 'text', text: 'sample' } }],
    }))
    const terminal = await open(app.project)
    await project(b)
    await expect(message).toHaveValue('')
    await expect(page.locator('.attachment')).toHaveCount(0)
    expect(await terminals()).toEqual([])
    await page.evaluate(id => (window as any).odex.terminals.kill(id), terminal)
    await message.fill('Draft B')
    await project(a)
    await expect(message).toHaveValue('Private draft for project A')
    await expect(page.locator('.attachment')).toHaveText('sample.txt')
    expect(await terminals()).toEqual([terminal])
    const first = await createChat(page, a)
    const second = await createChat(page, a)
    await select(page, first)
    expect(await terminals()).toEqual([])
    const term = await open(app.project)
    const buffer = () => page.evaluate(id => (window as any).odex.terminals.buffer(id), term)
    await page.evaluate(id => (window as any).odex.terminals.write(id, 'echo LOCAL_FIRST_CHAT\r'), term)
    await expect.poll(buffer).toContain('LOCAL_FIRST_CHAT')
    await page.evaluate(file => {
      const s = (window as any).__odexStore
      s.setState({ fileToOpen: { path: file, at: Date.now() } })
      s.getState().setUi({ sidePanelOpen: true, sidePanelTab: 'files' })
    }, path.join(app.project, 'main.py'))
    const file = page.getByRole('tab', { name: /main.py/ })
    await expect(file).toBeVisible()
    await select(page, second)
    await expect(file).toHaveCount(0)
    expect(await terminals()).toEqual([])
    expect(await buffer()).toBe('')
    await page.evaluate(async id => {
      await (window as any).odex.terminals.write(id, 'echo FOREIGN_WRITE\r')
      await (window as any).odex.terminals.kill(id)
    }, term)
    await select(page, first)
    await expect(file).toBeVisible()
    expect(await terminals()).toEqual([term])
    expect(await buffer()).not.toContain('FOREIGN_WRITE')
    await page.evaluate(threadId => (window as any).odex.request('thread/delete', { threadId }), first)
    await expect.poll(terminals).toEqual([terminal])
  } finally {
    await app.close()
    mock.stop()
  }
})

test('small wheel input detaches from streamed text, restores per chat and follows again', async () => {
  const mock = await startMock([])
  const app = await launch({ mockUrl: mock.url })
  const { page } = app
  try {
    await engineReady(page)
    const project = await addProject(page, app.project)
    const first = await createChat(page, project)
    const second = await createChat(page, project)
    await select(page, first)
    await page.evaluate(id => {
      const s = (window as any).__odexStore.getState()
      const turns = Array.from({ length: 100 }, (_, i) => ({
        id: 'turn' + i, threadId: id, status: 'completed', mode: 'default',
        items: [{ type: 'agentMessage', id: 'row' + i, text: 'Message ' + i + ' — ' + 'some words '.repeat(i % 8 * 7 + 1) }],
      }))
      s.patchThread(id, { turns, loaded: true })
    }, first)
    const delta = () => page.evaluate(threadId => (window as any).__odexStore.getState().applyNotification('item/delta', {
      threadId, turnId: 'turn99', itemId: 'row99', delta: { type: 'agentMessage', text: '\n\n' + 'streaming output '.repeat(80) },
    }), first)
    const log = page.getByRole('log', { name: 'Conversation' })
    const top = () => log.evaluate(el => el.scrollTop)
    const gap = () => log.evaluate(el => el.scrollHeight - el.clientHeight - el.scrollTop)
    const jump = page.getByRole('button', { name: 'Jump to latest' })
    await expect.poll(top).toBeGreaterThan(4000)
    await expect.poll(gap).toBeLessThanOrEqual(1)
    await log.hover()
    await page.mouse.wheel(0, -24)
    await expect.poll(gap).toBeGreaterThan(5)
    await expect(jump).toBeVisible()
    const reading = await top()
    await delta()
    await expect.poll(gap).toBeGreaterThan(80)
    expect(Math.abs((await top()) - reading)).toBeLessThan(3)
    await page.mouse.wheel(0, -950)
    await expect.poll(top).toBeLessThan(reading - 700)
    const before = await top()
    await select(page, second)
    await expect(jump).toHaveCount(0)
    await delta()
    await select(page, first)
    await expect.poll(async () => Math.abs((await top()) - before)).toBeLessThan(4)
    await jump.click()
    await expect.poll(gap).toBeLessThanOrEqual(1)
    const oldBottom = await top()
    await delta()
    await expect.poll(top).toBeGreaterThan(oldBottom + 40)
    await expect.poll(gap).toBeLessThanOrEqual(1)
    await log.press('Home')
    await expect.poll(top).toBe(0)
    await log.hover()
    await page.mouse.wheel(0, 450)
    await expect.poll(top).toBeGreaterThan(100)
    await log.press('End')
    await expect.poll(gap).toBeLessThanOrEqual(1)
    await page.evaluate(threadId => (window as any).__odexStore.getState().applyNotification('item/delta', {
      threadId, turnId: 'turn99', itemId: 'row99',
      delta: { type: 'agentMessage', text: '\n\n```text\n' + 'wide output '.repeat(80) + '\n```\n' },
    }), first)
    await log.locator('.code-block pre').last().hover()
    await page.mouse.wheel(0, -160)
    await expect.poll(gap).toBeGreaterThan(100)
    await log.hover()
    for (let i = 0; i < 24 && (await top()) > 0; i++) await page.mouse.wheel(0, -850)
    await expect.poll(top).toBe(0)
    await delta()
    await expect(jump).toBeVisible()
    expect(await top()).toBe(0)
  } finally {
    await app.close()
    mock.stop()
  }
})

test('ordinary and persistent goals run a read-only team and share its token budget', async () => {
  const mock = await startMock([
    { when: { last_user_contains: 'Swarm worker ' }, reply: { kind: 'text', text: 'Stage reviewed.' } },
    { when: { last_user_contains: 'Your read-only swarm inspected' }, reply: { kind: 'text', text: 'CHECKPOINT: Review verified.\nGOAL: DONE' } },
    { when: {}, reply: { kind: 'text', text: 'Demo' } },
  ])
  const app = await launch({ mockUrl: mock.url })
  const { page } = app
  try {
    await engineReady(page)
    const id = await createChat(page, await addProject(page, app.project))
    await select(page, id)
    const message = page.getByRole('textbox', { name: 'Message', exact: true })
    await message.fill('Verify the stage')
    await page.getByRole('button', { name: 'Set a goal' }).click()
    const dialog = page.getByRole('dialog', { name: 'Set a goal' })
    await dialog.getByLabel('Goal swarm workers').selectOption('2')
    await dialog.getByRole('button', { name: 'Start goal' }).click()
    const row = page.getByRole('status', { name: 'Goal' })
    await expect(row).toContainText('done', { timeout: 15000 })
    await row.getByRole('button', { name: 'View goal swarm' }).click()
    await expect(page.getByRole('heading', { name: 'Work complete' })).toBeVisible()
    const board = () => page.evaluate(async threadId => (await (window as any).odex.request('swarm/read', { threadId })).board, id)
    const team = await board()
    expect(team.jobs).toHaveLength(2)
    for (const job of team.jobs) {
      expect(job).toMatchObject({ status: 'completed', assignment: { write: false }, report: 'Stage reviewed.' })
    }
    await row.getByRole('button', { name: 'Clear goal' }).click()
    await expect(row).toHaveCount(0)
    await message.fill('/goal --persistent --swarm=2 --tokens 1 Verify the stage again')
    await message.press('Enter')
    await expect(row).toContainText('Persistent goal')
    await expect(row).toContainText('budget used up')
    expect((await board()).id).not.toBe(team.id)
    const requests = await mock.requests()
    const leads = requests.filter(r => r.body.messages.at(-1)?.content?.includes('Your read-only swarm inspected'))
    expect(leads).toHaveLength(1)
  } finally {
    await app.close()
    mock.stop()
  }
})

test('persistent goal saves milestones and waits for Resume across restart', async () => {
  const mock = await startMock([
    { when: { last_user_contains: '[goal] Resume' }, reply: { kind: 'text', text: 'CHECKPOINT: Restart verified.\nGOAL: DONE' } },
    { when: { last_user_contains: '[goal] Continue' }, reply: { kind: 'stall', ms: 120000 } },
    { when: { last_user_contains: 'Goal: Build the game' }, reply: { kind: 'text', text: 'CHECKPOINT: Jump works. Verify restart next.\nGOAL: CONTINUE' } },
    { when: {}, reply: { kind: 'text', text: 'Demo' } },
  ])
  let app = await launch({ mockUrl: mock.url })
  try {
    let { page } = app
    await engineReady(page)
    const project = await addProject(page, app.project)
    await page.evaluate(id => (window as any).__odexStore.getState().setUi({ newThreadProjectId: id }), project)
    await page.getByRole('textbox', { name: 'Message', exact: true }).fill('Build the game')
    await page.getByRole('button', { name: 'Set a goal' }).click()
    const dialog = page.getByRole('dialog', { name: 'Set a goal' })
    await expect(dialog.getByLabel('Goal objective')).toHaveValue('Build the game')
    await dialog.getByRole('switch', { name: 'Persistent mode' }).check()
    await dialog.getByLabel('Time budget').fill('1h30m')
    await dialog.getByLabel('Token budget').fill('200k')
    await dialog.screenshot({ path: test.info().outputPath('persistent-mode.png') })
    await dialog.getByRole('button', { name: 'Start goal' }).click()
    const row = () => page.getByRole('status', { name: 'Goal' })
    await expect(row()).toContainText('Jump works.')
    await expect.poll(async () => (await mock.requests()).some(r => JSON.stringify(r.body).includes('[goal] Continue'))).toBe(true)
    const id = await page.evaluate(() => (window as any).__odexStore.getState().selectedThreadId)
    await app.close({ keep: true })
    app = await launch({ reuse: app })
    page = app.page
    await engineReady(page)
    await select(page, id)
    await expect(row()).toContainText('paused')
    await expect(row()).toContainText('Jump works.')
    await row().getByRole('button', { name: 'Resume goal' }).click()
    await expect(row()).toContainText('done')
    await row().getByRole('button', { name: 'Edit goal' }).click()
    await page.getByText('Recent checkpoints (2)').click()
    await expect(page.locator('.goal-log')).toContainText('Restart verified.')
    await page.getByRole('button', { name: 'Cancel', exact: true }).click()
    await row().getByRole('button', { name: 'Clear goal' }).click()
    await expect(row()).toHaveCount(0)
    const message = page.getByRole('textbox', { name: 'Message', exact: true })
    await message.fill('/goal --persistent --tokens 1 Build the game')
    await message.press('Enter')
    await expect(row()).toContainText('Persistent goal')
    await expect(row()).toContainText('budget used up')
  } finally {
    await app.close()
    mock.stop()
  }
})

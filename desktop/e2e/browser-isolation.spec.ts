import { expect, test } from '@playwright/test'
import fs from 'node:fs'
import http from 'node:http'
import type { AddressInfo } from 'node:net'
import path from 'node:path'
import { addProject, closeWindow, engineReady, host, launch, startMock } from './harness'

test('Full access releases only its own browser approvals and never grants a site in Auto', async () => {
  const mock = await startMock([
    { when: { last_role: 'user', last_user_contains: 'Show demo' }, reply: {
      kind: 'tool_calls', calls: [{ name: 'browser_navigate', arguments: { url: 'data:text/html,%3Ctitle%3EApprovalTest%3C/title%3E' } }],
    } },
    { when: {}, reply: { kind: 'text', text: 'Page checked.' } },
  ])
  const app = await launch({ mockUrl: mock.url })
  const { page } = app
  const rpc = (method: string, params: unknown) => page.evaluate(([m, p]) => (window as any).odex.request(m, p), [method, params] as const)
  const ask = (threadId: string) => rpc('turn/start', { threadId, input: [{ type: 'text', text: 'Show demo' }] })
  const pending = () => page.evaluate(() => (window as any).__odexStore.getState().serverRequests
    .filter((r: any) => r.method === 'approval/request').map((r: any) => r.params.threadId).sort())
  try {
    await engineReady(page)
    const projectId = await addProject(page, app.project)
    const a = (await rpc('thread/start', { projectId })).thread.id
    const b = (await rpc('thread/start', { projectId })).thread.id
    await page.evaluate(id => (window as any).__odexStore.getState().selectThread(id), a)
    await ask(a)
    await ask(b)
    await expect.poll(pending).toEqual([a, b].sort())
    await rpc('thread/update', { threadId: a, permissionMode: 'full-access' })
    await expect.poll(pending).toEqual([b])
    const done = async () => (await rpc('thread/read', { threadId: a })).turns.filter((t: any) => t.status === 'completed').length
    await expect.poll(done).toBe(1)
    await expect.poll(() => page.evaluate(async () => (await (window as any).odex.browser.state()).tabs.map((t: any) => t.title))).toContain('ApprovalTest')
    await ask(a)
    await expect.poll(done).toBe(2)
    expect(await pending()).toEqual([b])
    await rpc('thread/update', { threadId: a, permissionMode: 'auto' })
    await ask(a)
    await expect.poll(pending).toEqual([a, b].sort())
  } finally {
    await app.close()
    mock.stop()
  }
})

test('native browsers keep project drafts, sibling chats and background agents separate', async () => {
  const site = http.createServer((req, res) => {
    res.writeHead(200, { 'Content-Type': 'text/html' })
    res.end(`<title>Fixture ${req.url}</title><h1>Fixture</h1>`)
  })
  await new Promise<void>(resolve => site.listen(0, '127.0.0.1', resolve))
  const base = `http://127.0.0.1:${(site.address() as AddressInfo).port}`
  const mock = await startMock([
    { when: { last_role: 'user', last_user_contains: 'Open a background page' }, reply: {
      kind: 'tool_calls', calls: [{ name: 'browser_navigate', arguments: { url: base + '/agent' } }],
    } },
    { when: {}, reply: { kind: 'text', text: 'Done.' } },
  ])
  let app = await launch({ mockUrl: mock.url })
  const { page } = app
  const state = () => page.evaluate(() => (window as any).odex.browser.state())
  const history = () => page.evaluate(async () => (await (window as any).odex.browser.history()).map((h: any) => h.url))
  const visible = async () => (await host<{ onScreen: boolean; id: string }[]>(page, 'browserViews')).filter(t => t.onScreen).map(t => t.id)
  const draft = (project: string | null) => page.evaluate(async id => {
    const s = (window as any).__odexStore.getState()
    await s.selectThread(null)
    s.setUi({ newThreadProjectId: id, sidePanelOpen: true, sidePanelTab: 'browser' })
  }, project)
  const start = (projectId: string) => page.evaluate(async projectId => {
    const { thread } = await (window as any).odex.request('thread/start', { projectId })
    return thread.id as string
  }, projectId)
  const select = (id: string) => page.evaluate(id => (window as any).__odexStore.getState().selectThread(id), id)
  const open = async (suffix: string) => {
    const id: string = await page.evaluate(url => (window as any).odex.browser.newTab(url), base + suffix)
    await expect.poll(async () => (await state()).tabs.find((t: any) => t.id === id)?.title).toBe('Fixture ' + suffix)
    await expect.poll(visible).toEqual([id])
    return id
  }
  const mark = (id: string) => host(page, 'browserEval', id, `document.cookie='chat=${id}; path=/; Max-Age=3600'; localStorage.setItem('chat', '${id}'); true`)
  const read = (id: string) => host(page, 'browserEval', id, '[document.cookie, localStorage.getItem("chat")]')
  const empty = async () => {
    await expect.poll(async () => (await state()).tabs).toEqual([])
    await expect.poll(visible).toEqual([])
    await expect(page.locator('.browser-tab')).toHaveCount(0)
    await expect(page.getByRole('textbox', { name: 'Address' })).toHaveValue('')
    expect(await history()).toEqual([])
  }
  try {
    await engineReady(page)
    const project = await addProject(page, app.project)
    const other = path.join(app.project, '..', 'second')
    fs.mkdirSync(other)
    const second = await addProject(page, other)
    await draft(project)
    const first = await open('/first-project')
    await mark(first)
    const last = await open('/last-tab')
    expect(await read(last)).toEqual(['chat=' + first, first])
    await draft(second)
    await empty()
    const otherTab = await open('/second-project')
    expect(await read(otherTab)).toEqual(['', null])
    await draft(null)
    await empty()
    await draft(project)
    await expect.poll(visible).toEqual([last])
    expect((await state()).tabs.map((t: any) => t.id)).toEqual([first, last])

    const a = await start(project)
    const b = await start(project)
    await select(a)
    await empty()
    const tabA = await open('/chat-a')
    expect(await read(tabA)).toEqual(['', null])
    await mark(tabA)
    await select(b)
    await empty()
    const tabB = await open('/chat-b')
    expect(await read(tabB)).toEqual(['', null])
    await mark(tabB)
    // A delayed command from the old panel cannot show, navigate or close its tab.
    await page.evaluate(async ({ id, threadId }) => {
      const { browser, request } = (window as any).odex
      await browser.show(id)
      await browser.navigate(id, 'about:blank')
      await browser.close(id)
      await request('turn/start', { threadId, input: [{ type: 'text', text: 'Open a background page' }] })
    }, { id: tabA, threadId: a })
    await expect.poll(async () => (await host<{ url: string }[]>(page, 'browserViews')).some(t => t.url === base + '/agent')).toBe(true)
    expect((await state()).tabs.map((t: any) => t.id)).toEqual([tabB])
    expect(await visible()).toEqual([tabB])
    expect(await history()).toEqual([base + '/chat-b'])
    await page.evaluate(async () => {
      await (window as any).odex.browser.clearHistory()
      await (window as any).odex.browser.clearData()
    })
    expect(await history()).toEqual([])
    await expect.poll(() => read(tabB)).toEqual(['', null])
    await select(a)
    await expect.poll(async () => (await state()).tabs.map((t: any) => t.url)).toEqual([base + '/chat-a', base + '/agent'])
    await page.evaluate(id => (window as any).odex.browser.show(id), tabA)
    await expect.poll(visible).toEqual([tabA])
    expect(await read(tabA)).toEqual(['chat=' + tabA, tabA])
    expect(await history()).toContain(base + '/chat-a')
    expect(await history()).not.toContain(base + '/chat-b')
    // A popup inherits the opener's profile instead of becoming a global tab.
    await host(page, 'browserCdp', tabA, 'Runtime.evaluate', { expression: 'void window.open("/popup")', userGesture: true })
    await expect.poll(async () => (await state()).tabs.map((t: any) => t.url)).toContain(base + '/popup')
    const popup = (await state()).activeId
    await expect.poll(visible).toEqual([popup])
    await expect.poll(() => read(popup)).toEqual(['chat=' + tabA, tabA])
    await draft(second)
    await expect.poll(visible).toEqual([otherTab])
    expect((await state()).tabs.map((t: any) => t.id)).toEqual([otherTab])

    // Opening this chat in another window should only reparent its own page.
    const [pop] = await Promise.all([
      app.app.waitForEvent('window'),
      page.evaluate(id => (window as any).odex.win.newWindow(id), a),
    ])
    await engineReady(pop)
    await expect.poll(() => pop.evaluate(() => (window as any).__odexStore.getState().selectedThreadId)).toBe(a)
    await pop.evaluate(() => (window as any).__odexStore.getState().setUi({ sidePanelOpen: true, sidePanelTab: 'browser' }))
    await expect.poll(async () => (await visible()).sort()).toEqual([otherTab, popup].sort())
    expect((await state()).activeId).toBe(otherTab)
    expect(await pop.evaluate(async () => (await (window as any).odex.browser.state()).activeId)).toBe(popup)
    await closeWindow(pop)
    await expect.poll(visible).toEqual([otherTab])

    // Check the on-disk profiles too. Neither browser should see unassigned legacy history.
    await app.close({ keep: true })
    fs.writeFileSync(path.join(app.home, 'browser-history.json'), JSON.stringify([{ url: base + '/legacy', title: 'Legacy', at: 1 }]))
    app = await launch({ reuse: app })
    await engineReady(app.page)
    const reopen = (thread: string) => app.page.evaluate(async ({ thread, url }) => {
      const w = window as any
      await w.__odexStore.getState().selectThread(thread)
      const urls = (await w.odex.browser.history()).map((h: any) => h.url)
      const id = await w.odex.browser.newTab(url)
      return { urls, id }
    }, { thread, url: base + '/restored' })
    const restoredA = await reopen(a)
    expect(restoredA.urls).toContain(base + '/chat-a')
    expect(restoredA.urls).not.toContain(base + '/legacy')
    await expect.poll(() => host(app.page, 'browserEval', restoredA.id, 'localStorage.getItem("chat")')).toBe(tabA)
    const restoredB = await reopen(b)
    expect(restoredB.urls).toEqual([])
    await expect.poll(() => host(app.page, 'browserEval', restoredB.id, 'document.title')).toBe('Fixture /restored')
    expect(await host(app.page, 'browserEval', restoredB.id, 'localStorage.getItem("chat")')).toBeNull()
  } finally {
    await app.close()
    mock.stop()
    site.close()
  }
})

import { test, expect, type Page } from '@playwright/test'
import fs from 'node:fs'
import path from 'node:path'
import { addProject, engineReady, launch, startMock, type Launched, type Mock } from './harness'
import type { SwarmBoard } from '../shared-types/src/generated/SwarmBoard'

let app: Launched
let mock: Mock
const rpc = (p: Page, method: string, params: unknown) => p.evaluate(([m, a]) => (window as any).odex.request(m, a), [method, params] as const)
const selected = () => app.page.evaluate(() => (window as any).__odexStore.getState().selectedThreadId)
const getBoard = async (): Promise<SwarmBoard> => (await rpc(app.page, 'swarm/read', { threadId: await selected() })).board
const shot = async (name: string) => {
  if (process.env.ODEX_SHOTS) await app.page.screenshot({ path: path.join(process.env.ODEX_SHOTS, name + '.png') })
}

test.beforeEach(async () => {
  mock = await startMock([
    { when: { structured_name: 'swarm_plan', any_contains: 'Fallback case' }, reply: { kind: 'text', text: 'invalid plan' } },
    { when: { structured_name: 'swarm_plan' }, reply: { kind: 'text', text: JSON.stringify({ tasks: [
      { id: 'w1', task: 'Check the sample' }, { id: 'w2', task: 'Map dependencies' }, { id: 'w3', task: 'Review findings' },
    ] }) } },
    { when: { structured: true }, reply: { kind: 'text', text: '{"title":"Fixture"}' } },
    { when: { last_user_contains: 'Live update case', has_tool: 'swarm_board' }, reply: { kind: 'text', text: 'Initial analysis. '.repeat(135) }, times: 1 },
    { when: { last_user_contains: 'Inspect the schema too', has_tool: 'swarm_board' }, reply: { kind: 'text', text: 'Included the schema.' } },
    { when: { last_user_contains: 'Review the project before release', has_tool: 'swarm_board' }, reply: { kind: 'stall', ms: 45000 } },
    { when: { last_user_contains: 'Swarm worker w2', any_contains: 'Make a change', last_role: 'user' }, reply: { kind: 'tool_calls', calls: [
      { name: 'write_file', arguments: { path: 'team.txt', content: 'other version\n' } },
    ] }, times: 1 },
    { when: { last_user_contains: 'Swarm worker w1', any_contains: 'Make a change', last_role: 'user' }, reply: { kind: 'tool_calls', calls: [
      { name: 'write_file', arguments: { path: 'team.txt', content: 'from worker\n' } },
    ] }, times: 1 },
    { when: { last_user_contains: 'Swarm worker w1', has_tool: 'swarm_delegate', last_role: 'user' }, reply: { kind: 'tool_calls', calls: [
      { name: 'swarm_board', arguments: {} },
      { name: 'swarm_message', arguments: { to: 'w2', text: 'Please check the imports.' } },
      { name: 'swarm_delegate', arguments: { role: 'Auditor', task: 'Check consistency' } },
    ] }, times: 1 },
    { when: { last_user_contains: 'You are the swarm team lead' }, reply: { kind: 'text', text: 'Consolidated team report.' } },
    { when: { has_tool: 'swarm_board' }, reply: { kind: 'text', text: 'Independent findings.' } },
    { when: {}, reply: { kind: 'text', text: 'Regular answer.' } },
  ], { models: ['mock-coder', 'muse-glimmer'] })
  app = await launch({ mockUrl: mock.url, theme: 'dark' })
  await engineReady(app.page)
  await expect(app.page.locator('[data-chip="model"]')).toHaveText('mock-coder')
})
test.afterEach(async () => {
  await app?.close()
  mock?.stop()
})

test('lead plans a team, schedules nested work, delivers messages and synthesizes reports', async () => {
  const p = app.page
  await p.getByRole('textbox', { name: 'Message', exact: true }).fill('Explore this project')
  await p.getByRole('button', { name: 'Swarm mode' }).click()
  await expect(p.getByLabel('Team objective')).toHaveValue('Explore this project')
  await p.getByLabel('Parallel workers').selectOption('1')
  await p.getByLabel('Allow nested delegation').check()
  const model = p.getByLabel('Worker 2 model')
  await model.selectOption({ index: 2 })
  await p.getByRole('heading', { name: 'Build a team' }).scrollIntoViewIfNeeded()
  await shot('swarm-setup')
  await p.getByRole('button', { name: 'Start swarm', exact: true }).click()
  await expect(p.getByRole('heading', { name: 'Work complete' })).toBeVisible()
  await expect(p.getByText('Consolidated team report.').first()).toBeVisible()
  const b = await getBoard()
  expect(b.jobs.map(j => j.assignment.role)).toEqual(['Researcher', 'Architect', 'Reviewer', 'Auditor'])
  expect(b.jobs[0].assignment.task).toBe('Check the sample')
  expect(b.jobs[3].parent).toBe('w1')
  expect(b.messages[0]).toMatchObject({ from: 'w1', to: 'w2', text: 'Please check the imports.' })
  const requests = await mock.requests()
  expect(requests.some(r => r.body.model === 'muse-glimmer' && JSON.stringify(r.body.messages).includes('Please check the imports.'))).toBe(true)
  const nested = requests.find(r => JSON.stringify(r.body.messages).includes('Swarm worker w4'))?.body
  expect(nested).toBeTruthy()
  const nestedTools = nested.tools.map((t: any) => t.function.name)
  expect(nestedTools).toContain('swarm_message')
  expect(nestedTools).not.toContain('swarm_delegate')
  expect(nestedTools).not.toContain('write_file')
  expect(nestedTools).not.toContain('apply_patch')
  await shot('swarm-complete')
  const threadId = b.threadId
  await p.getByRole('button', { name: 'Open worker' }).first().click()
  await expect.poll(selected).toBe(b.jobs[0].threadId)
  await p.getByRole('button', { name: 'Return to lead' }).click()
  await expect.poll(selected).toBe(threadId)
  await app.close({ keep: true })
  app = await launch({ reuse: app })
  await engineReady(app.page)
  expect((await rpc(app.page, 'swarm/read', { threadId })).board.jobs).toEqual(b.jobs)
})

test('bounded queue, live messages, cancellation and stale run protection', async () => {
  const p = app.page
  const box = p.getByRole('textbox', { name: 'Message', exact: true })
  await box.fill('/swarm Review the project before release')
  await box.press('Escape')
  await box.press('Enter')
  await expect(p.getByLabel('Team objective')).toHaveValue('Review the project before release')
  await p.getByLabel('Parallel workers').selectOption('2')
  await p.getByRole('button', { name: 'Start swarm', exact: true }).click()
  await expect(p.getByText('2 running · 1 queued')).toBeVisible()
  const board = await getBoard()
  const threadId = board.threadId
  expect(board.jobs.map(j => j.status)).toEqual(['running', 'running', 'queued'])
  await expect(rpc(p, 'thread/update', { threadId: board.jobs[0].threadId, permissionMode: 'auto' })).rejects.toThrow(/swarm to finish/)
  await expect(rpc(p, 'swarm/control', { threadId, runId: 'stale', action: 'cancel' })).rejects.toThrow(/replaced/)
  await p.getByLabel('Team message', { exact: true }).fill('Investigate the docs too.')
  await p.getByRole('button', { name: 'Send team message' }).click()
  await expect(p.getByText('Investigate the docs too.')).toBeVisible()
  await shot('swarm-working')
  await p.getByRole('button', { name: 'Cancel w3' }).click()
  await expect.poll(async () => (await getBoard()).jobs[2].status).toBe('cancelled')
  await p.getByRole('button', { name: 'Stop swarm' }).click()
  await expect(p.getByRole('heading', { name: 'Swarm stopped' })).toBeVisible()
  expect((await getBoard()).jobs.every(j => j.status === 'cancelled')).toBe(true)
  await p.getByRole('button', { name: 'Swarm mode' }).click()
  await box.fill('Normal chat after a swarm')
  await box.press('Enter')
  await expect(p.getByText('Regular answer.')).toBeVisible()
})

test('a direct message during inference reaches the worker before its final report', async () => {
  const p = app.page
  const box = p.getByRole('textbox', { name: 'Message', exact: true })
  await p.getByRole('button', { name: 'Swarm mode' }).click()
  await p.getByRole('button', { name: 'Remove worker 3' }).click()
  await p.getByRole('button', { name: 'Remove worker 2' }).click()
  await box.fill('Live update case')
  await box.press('Enter')
  await expect.poll(async () => (await mock.requests()).some(r =>
    JSON.stringify(r.body.messages).includes('Swarm worker w1'))).toBe(true)
  const b = await getBoard()
  expect(b.jobs[0].status).toBe('running')
  await rpc(p, 'swarm/control', { threadId: b.threadId, runId: b.id, action: 'message', target: 'w1', text: 'Inspect the schema too' })
  await expect(p.getByRole('heading', { name: 'Work complete' })).toBeVisible({ timeout: 25000 })
  expect((await getBoard()).jobs[0].report).toBe('Included the schema.')
  const requests = await mock.requests()
  const updated = requests.filter(r => JSON.stringify(r.body.messages).includes('Inspect the schema too'))
  expect(updated).toHaveLength(1)
  expect(JSON.stringify(updated[0].body.messages)).toContain('Initial analysis.')
})

test('invalid plans fall back to roles and changing chats leaves normal Send active', async () => {
  const p = app.page
  await p.getByRole('button', { name: 'Swarm mode' }).click()
  await p.getByLabel('Team objective').fill('Fallback case')
  await p.getByLabel('Worker 1 task').fill('Inspect the changelog')
  await p.getByRole('button', { name: 'Start swarm', exact: true }).click()
  await expect(p.getByRole('heading', { name: 'Work complete' })).toBeVisible()
  const b = await getBoard()
  expect(b.jobs[0].assignment.task).toBe('Inspect the changelog')
  expect(b.jobs[1].assignment.task).toContain('Architect')
  const start = { threadId: b.threadId, objective: 'Invalid', workers: [{ role: 'Tester', task: '', write: false }], concurrency: 1, allowDelegation: false }
  await expect(rpc(p, 'swarm/start', { ...start, concurrency: 0 })).rejects.toThrow(/parallel slots/)
  await expect(rpc(p, 'swarm/start', { ...start, workers: [{ ...start.workers[0], model: 'missing' }] })).rejects.toThrow(/unavailable/)
  await expect(rpc(p, 'swarm/start', { ...start, workers: [{ ...start.workers[0], write: true }] })).rejects.toThrow(/Git project/)
  await p.getByRole('button', { name: 'New swarm' }).click()
  await expect(p.getByRole('button', { name: 'Start swarm from composer' })).toBeVisible()
  await p.evaluate(() => (window as any).__odexStore.getState().selectThread(null))
  const box = p.getByRole('textbox', { name: 'Message', exact: true })
  await box.fill('Normal chat')
  await expect(p.getByRole('button', { name: 'Send', exact: true })).toBeVisible()
  await box.press('Enter')
  await expect(p.getByText('Regular answer.')).toBeVisible()
  expect(await getBoard()).toBeNull()
})

async function prepareEditingTeam(p: Page) {
  await addProject(p, app.project)
  await p.locator('[data-chip="project"]').click()
  await p.getByRole('menuitem', { name: /^project/ }).click()
  await p.getByRole('button', { name: 'Swarm mode' }).click()
  await p.getByLabel('Team objective').fill('Make a change')
  await p.getByRole('button', { name: 'Remove worker 3' }).click()
  await p.getByLabel('Worker 1 editing').check()
  await p.getByLabel('Worker 1 task').fill('Write team.txt')
}

test('conflicting worker edits stay in their own checkouts', async () => {
  const p = app.page
  await prepareEditingTeam(p)
  await p.getByLabel('Worker 2 editing').check()
  await p.getByLabel('Worker 2 task').fill('Write another version of team.txt')
  await p.getByRole('button', { name: 'Start swarm', exact: true }).click()
  await expect(p.getByRole('heading', { name: 'Work complete' })).toBeVisible()
  const b = await getBoard()
  expect(b.jobs[0].branch).not.toEqual(b.jobs[1].branch)
  await p.getByRole('button', { name: 'Combine changes' }).click()
  await p.getByRole('button', { name: 'Combine', exact: true }).click()
  await expect(p.locator('.sw-merge')).toContainText('No changes applied')
  await expect(p.locator('.sw-merge')).toContainText('team.txt')
  expect(fs.existsSync(path.join(app.project, 'team.txt'))).toBe(false)
  for (const [index, job] of b.jobs.entries()) {
    const worker = await rpc(p, 'thread/read', { threadId: job.threadId })
    expect(fs.readFileSync(path.join(worker.thread.cwd, 'team.txt'), 'utf8')).toBe(index === 0 ? 'from worker\n' : 'other version\n')
  }
})

test('editing stays in a worker worktree until the user combines it', async () => {
  const p = app.page
  await prepareEditingTeam(p)
  await p.getByRole('button', { name: 'Remove worker 2' }).click()
  await p.getByRole('button', { name: 'Start swarm', exact: true }).click()
  await expect(p.getByRole('heading', { name: 'Work complete' })).toBeVisible()
  const b = await getBoard()
  const worker = await rpc(p, 'thread/read', { threadId: b.jobs[0].threadId })
  expect(worker.thread.runMode).toBe('worktree')
  expect(fs.readFileSync(path.join(worker.thread.cwd, 'team.txt'), 'utf8')).toBe('from worker\n')
  const file = path.join(app.project, 'team.txt')
  expect(fs.existsSync(file)).toBe(false)
  await p.getByRole('button', { name: 'Combine changes' }).click()
  await p.getByRole('button', { name: 'Combine', exact: true }).click()
  await expect(p.getByText('Applied to your checkout for review')).toBeVisible()
  expect(fs.readFileSync(file, 'utf8')).toMatch(/^from worker\r?\n$/)
})

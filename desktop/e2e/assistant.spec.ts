import { test, expect, type Page } from '@playwright/test'
import fs from 'node:fs'
import path from 'node:path'
import { desktopDir, engineReady, launch, startMock, type Launched, type Mock } from './harness'

// The personal assistant page against the real engine: setup, tasks, reminders, routines,
// memory, the activity log, connectors, and a conversation that uses the assistant's tools.
// Set ODEX_SHOTS=<dir> to save screenshots of the page.

const FIXTURE = path.join(desktopDir, 'e2e', 'fixtures', 'mcp-server.mjs')
const NODE = process.execPath
const SHOTS = process.env.ODEX_SHOTS
const REPLY = 'Noted. I also added the task.'

let mock: Mock
let L: Launched

const nav = (page: Page, name: string) => page.locator('.sidebar').getByRole('button', { name: new RegExp(`^${name}`) })
const tab = (page: Page, id: string) => page.getByTestId(`assistant-tab-${id}`)
const state = (page: Page) => page.evaluate(async () => (window as any).odex.request('assistant/state', {}))

async function shot(page: Page, name: string): Promise<void> {
  if (!SHOTS) return
  fs.mkdirSync(SHOTS, { recursive: true })
  await page.waitForTimeout(250)
  await page.screenshot({ path: path.join(SHOTS, `${name}.png`) })
}

test.beforeAll(async () => {
  mock = await startMock([
    { when: { structured: true }, reply: { kind: 'text', text: '{"title":"Dinner plans"}' } },
    {
      when: { last_role: 'user', last_user_contains: 'vegetarian' },
      reply: {
        kind: 'tool_calls',
        calls: [
          { name: 'memory', arguments: { action: 'remember', text: 'The user is vegetarian.' } },
          { name: 'tasks', arguments: { action: 'add', title: 'Book a table for Friday' } },
        ],
      },
    },
    { when: { last_role: 'tool' }, reply: { kind: 'text', text: REPLY } },
    { when: {}, reply: { kind: 'text', text: 'OK.' } },
  ])
  L = await launch({ mockUrl: mock.url })
  await engineReady(L.page)
})

test.afterAll(async () => {
  await L?.close()
  mock?.stop()
})

test('the page opens, and the setup names the assistant and the user', async () => {
  const { page } = L
  await nav(page, 'Assistant').click()
  await expect(page.getByTestId('assistant-page')).toBeVisible()
  await expect(page.getByRole('heading', { level: 1, name: 'Assistant' })).toBeVisible()
  await expect(page.getByTestId('assistant-today')).toContainText('Nothing is due today.')
  await shot(page, 'assistant-first-run')

  // a fresh assistant suggests its own setup
  await page.getByTestId('suggestion-setup').click()
  const dlg = page.getByRole('dialog', { name: 'Set up your assistant' })
  await expect(dlg).toBeVisible()
  await dlg.getByLabel('Its name').fill('Juno')
  await dlg.getByLabel('What it calls you').fill('Sam')
  await dlg.getByLabel('What it should always know about you').fill('I work as a nurse and like short answers.')
  await expect(dlg).toContainText('its workspace')
  await dlg.getByRole('button', { name: 'Save' }).click()
  await expect(dlg).toBeHidden()

  await expect(page.getByRole('heading', { level: 1, name: 'Juno' })).toBeVisible()
  await expect(page.locator('.auto-header')).toContainText(/Good (morning|afternoon|evening), Sam/)
  await expect(page.getByTestId('suggestion-setup')).toHaveCount(0)
  const s = await state(page)
  expect(s.profile).toMatchObject({ name: 'Juno', userName: 'Sam', onboarded: true, proactive: true })
})

test('tasks: add with a due date, complete, reopen and delete', async () => {
  const { page } = L
  await tab(page, 'tasks').click()
  await page.getByLabel('New task').fill('Buy milk')
  await page.getByRole('button', { name: 'Add', exact: true }).click()
  const open = page.getByTestId('assistant-tasks-open')
  await expect(open).toContainText('Buy milk')
  await expect(tab(page, 'tasks')).toContainText('1')

  // an overdue task shows on Today
  await page.evaluate(async () => (window as any).odex.request('assistant/taskUpsert', { title: 'File the report', due: Date.now() - 3_600_000, done: false }))
  await expect(open).toContainText('File the report')
  await expect(open).toContainText('Overdue')
  await tab(page, 'today').click()
  await expect(page.getByTestId('assistant-today')).toContainText('File the report')
  await expect(page.getByTestId('suggestion-overdue')).toBeVisible()
  await shot(page, 'assistant-today')

  await tab(page, 'tasks').click()
  await page.getByRole('checkbox', { name: 'Complete Buy milk' }).click()
  await expect(open).not.toContainText('Buy milk')
  await expect(page.getByRole('region', { name: 'Completed (1)' })).toBeVisible()
  await page.getByRole('region', { name: 'Completed (1)' }).getByRole('button', { name: 'Show' }).click()
  await page.getByRole('checkbox', { name: 'Reopen Buy milk' }).click()
  await expect(open).toContainText('Buy milk')

  await open.getByRole('button', { name: 'Edit Buy milk' }).click()
  const dlg = page.getByRole('dialog', { name: 'Edit task' })
  await dlg.getByLabel('Task').fill('Buy oat milk')
  await dlg.getByLabel('Notes').fill('The barista kind')
  await dlg.getByRole('button', { name: 'Save' }).click()
  await expect(dlg).toBeHidden()
  await expect(open).toContainText('Buy oat milk')
  await expect(open).toContainText('The barista kind')

  await open.getByRole('button', { name: 'Delete File the report' }).click()
  await expect(open).not.toContainText('File the report')
  const s = await state(page)
  expect(s.tasks.map((t: any) => t.title)).toEqual(['Buy oat milk'])
  await shot(page, 'assistant-tasks')
})

test('reminders: set one, it is planned, dismiss it', async () => {
  const { page } = L
  await tab(page, 'reminders').click()
  await page.getByLabel('New reminder').fill('Call the dentist')
  await page.getByLabel('Repeat').selectOption('weekly')
  await page.getByRole('button', { name: 'Set', exact: true }).click()
  const list = page.getByTestId('assistant-reminders')
  await expect(list).toContainText('Call the dentist')
  await expect(list).toContainText('weekly')
  await shot(page, 'assistant-reminders')

  await tab(page, 'activity').click()
  await page.getByRole('tab', { name: /^Planned/ }).click()
  await expect(page.getByRole('region', { name: 'Planned' })).toContainText('Call the dentist')
  await page.getByRole('tab', { name: 'Done' }).click()
  await expect(page.getByTestId('assistant-page')).toContainText('Set reminder: Call the dentist')

  await tab(page, 'reminders').click()
  await list.getByRole('button', { name: 'Dismiss' }).click()
  await expect(list).not.toContainText('Call the dentist')
  await expect(page.getByRole('region', { name: 'Past (1)' })).toBeVisible()
})

test('routines: a preset becomes a routine, and Automations labels it', async () => {
  const { page } = L
  await tab(page, 'routines').click()
  await page.getByTestId('routine-preset-morning').click()
  const list = page.getByTestId('assistant-routines')
  await expect(list).toContainText('Morning briefing')
  await expect(list).toContainText('Daily at 08:00')
  await expect(page.getByTestId('routine-preset-morning')).toBeDisabled()
  await expect(page.getByTestId('routine-preset-morning')).toContainText('Added')

  // a custom routine through the editor
  await page.getByRole('button', { name: 'New routine' }).click()
  const dlg = page.getByRole('dialog', { name: 'New routine' })
  await dlg.getByLabel('Name').fill('Inbox check')
  await dlg.getByLabel('What should the assistant do each time?').fill('Check my inbox and list what needs an answer today.')
  await dlg.getByRole('radio', { name: 'Weekdays' }).click()
  await expect(dlg.getByLabel('Schedule preview')).toContainText('Weekdays at 08:00')
  await dlg.getByRole('button', { name: 'Create' }).click()
  await expect(dlg).toBeHidden()
  await expect(list).toContainText('Inbox check')
  await shot(page, 'assistant-routines')

  const s = await state(page)
  expect(s.routines.map((a: any) => a.name).sort()).toEqual(['Inbox check', 'Morning briefing'])
  expect(s.routines.every((a: any) => a.cwd === s.workspace && a.permissionMode === 'auto')).toBe(true)

  await nav(page, 'Automations').click()
  const card = page.getByRole('article', { name: 'Morning briefing' })
  await expect(card).toContainText('Assistant routine')
  // editing a routine happens on the assistant page
  await card.getByRole('button', { name: 'Edit' }).click()
  await expect(page.getByTestId('assistant-routines')).toBeVisible()
})

test('memory: remember by hand, forget by topic', async () => {
  const { page } = L
  await tab(page, 'memory').click()
  await expect(page.getByRole('region', { name: 'About you' })).toContainText('Calls you Sam.')
  await page.getByLabel('New memory').fill('My sister Ana lives in Lisbon')
  await page.getByRole('button', { name: 'Remember' }).click()
  const list = page.getByTestId('assistant-memories')
  await expect(list).toContainText('My sister Ana lives in Lisbon')
  await page.getByLabel('Forget', { exact: true }).fill('Ana')
  await page.getByRole('button', { name: 'Forget', exact: true }).click()
  await expect(list).not.toContainText('Ana')
  expect((await state(page)).memories).toHaveLength(0)
})

test('asking starts an assistant conversation that remembers and plans', async () => {
  const { page } = L
  await nav(page, 'Assistant').click()
  await page.getByLabel('Ask Juno').fill('I am vegetarian, keep that in mind for dinner plans')
  await page.getByRole('button', { name: 'Ask', exact: true }).click()

  // the conversation opens as a thread, marked as the assistant's
  const header = page.locator('.thread-header')
  await expect(header.getByRole('button', { name: 'assistant' })).toBeVisible()
  await expect(page.locator('.thread-view')).toContainText(REPLY, { timeout: 60_000 })
  // it is not listed with the coding threads
  await expect(page.locator('.sidebar-scroll')).not.toContainText('Dinner plans')

  // the model was told who it is, and got the assistant's tools
  const reqs = await mock.requests()
  const first = reqs.find((r: any) => (r.body?.tools ?? []).length > 0 && JSON.stringify(r.body?.messages ?? r.body?.input ?? '').includes('vegetarian'))
  expect(first).toBeTruthy()
  const body = JSON.stringify(first.body)
  expect(body).toContain('Juno')
  expect(body).toContain('I work as a nurse')
  const tools = (first.body.tools ?? []).map((t: any) => t.function?.name ?? t.name)
  for (const name of ['memory', 'tasks', 'reminders', 'routines', 'notify']) expect(tools).toContain(name)

  await header.getByRole('button', { name: 'assistant' }).click()
  await expect(page.getByTestId('assistant-page')).toBeVisible()
  await tab(page, 'today').click()
  await expect(page.getByTestId('assistant-conversations').getByRole('listitem')).toHaveCount(1)

  await tab(page, 'memory').click()
  await expect(page.getByTestId('assistant-memories')).toContainText('The user is vegetarian.')
  await tab(page, 'tasks').click()
  await expect(page.getByTestId('assistant-tasks-open')).toContainText('Book a table for Friday')
  await tab(page, 'activity').click()
  await expect(page.getByTestId('assistant-page')).toContainText('Remembered: The user is vegetarian.')
  await expect(page.getByTestId('assistant-page')).toContainText('Added task: Book a table for Friday')
  await shot(page, 'assistant-activity')
})

test('connectors: a read-only connector offers only its reading tools', async () => {
  const { page } = L
  await page.evaluate(
    async ([node, fixture]) => {
      await (window as any).odex.request('mcp/upsert', { name: 'notes', server: { command: node, args: [fixture], env: {}, headers: {}, disabled_tools: [], auto_approve_tools: [], keywords: [], project_files: [] } })
    },
    [NODE, FIXTURE] as const,
  )
  await nav(page, 'Assistant').click()
  await tab(page, 'connectors').click()
  const list = page.getByTestId('assistant-connectors')
  await expect(list).toContainText('notes')
  await expect(list).toContainText('2/2 tools offered', { timeout: 30_000 })

  await page.getByLabel('Access for notes').selectOption('read_only')
  // `echo` is marked read-only by the server; `add` is not and its name does not read
  await expect(list).toContainText('1/2 tools offered')
  const servers = await page.evaluate(async () => (await (window as any).odex.request('mcp/list', {})).servers)
  const notes = servers.find((s: any) => s.name === 'notes')
  expect(notes.readOnly).toBe(true)
  expect(notes.tools.filter((t: any) => t.enabled).map((t: any) => t.name)).toEqual(['echo'])
  await shot(page, 'assistant-connectors')

  await page.getByLabel('Access for notes').selectOption('full')
  await expect(list).toContainText('2/2 tools offered')
})

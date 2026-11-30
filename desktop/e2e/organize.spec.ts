import { test, expect, type Locator, type Page } from '@playwright/test'
import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { addProject, desktopDir, engineReady, launch, startMock, type Launched, type Mock } from './harness'

/**
 * Sidebar organisation and the IDE bridge: user-named thread sections inside a project,
 * permanent worktrees as projects of their own, and `/ide-context` (the editor's active file,
 * selection and open files attached to each message).
 */

const shots = process.env.ODEX_SHOTS_DIR || path.join(desktopDir, 'test-results', process.env.ODEX_OUT || 'out', 'organize-shots')

let mock: Mock
let L: Launched
let projectId: string
const ids: Record<string, string> = {}

function git(args: string[], cwd: string): string {
  return execFileSync('git', ['-c', 'user.email=e2e@odex.test', '-c', 'user.name=e2e', ...args], { cwd, encoding: 'utf8' })
}

async function rpc<T = any>(page: Page, method: string, params: unknown): Promise<T> {
  return page.evaluate(([m, p]) => (window as any).odex.request(m, p), [method, params] as const) as Promise<T>
}

async function thread(page: Page, id: string): Promise<any> {
  return (await rpc(page, 'thread/read', { threadId: id })).thread
}

async function projects(page: Page): Promise<any[]> {
  return (await rpc(page, 'project/list', {})).projects
}

const projectBlock = (page: Page, name: string) => page.locator(`.sidebar-section[data-project="${name}"]`)
const sectionBlock = (page: Page, name: string) => page.locator(`.thread-section[data-section="${name}"]`)
const row = (scope: Page | Locator, name: string) => scope.locator('.thread-row', { hasText: name })
const box = (page: Page) => page.getByRole('textbox', { name: 'Message' })
const ideChip = (page: Page) => page.locator('[data-chip="ide"]')

async function projectMenu(page: Page, name: string, item: string | RegExp): Promise<void> {
  const header = projectBlock(page, name).locator('.sidebar-section-header')
  await header.hover()
  await header.locator('button[aria-label="Project actions"]').click()
  await page.getByRole('menuitem', { name: item }).click()
}

async function threadMenu(page: Page, name: string, item: string | RegExp): Promise<void> {
  await row(page, name).first().click({ button: 'right' })
  await page.getByRole('menuitem', { name: item }).click()
}

async function sectionMenu(page: Page, name: string, item: string): Promise<void> {
  const header = sectionBlock(page, name).locator('.thread-section-header')
  await header.hover()
  await header.getByRole('button', { name: `Section actions: ${name}` }).click()
  await page.getByRole('menuitem', { name: item }).click()
}

/** Answer the app's one-line prompt dialog. */
async function answer(page: Page, title: string, text: string): Promise<void> {
  const dlg = page.getByRole('dialog', { name: title })
  await dlg.locator('input').fill(text)
  await dlg.locator('input').press('Enter')
  await expect(dlg).toHaveCount(0)
}

async function shoot(page: Page, name: string): Promise<void> {
  if (!process.env.ODEX_SHOTS) return
  fs.mkdirSync(shots, { recursive: true })
  await page.screenshot({ path: path.join(shots, `${name}.png`) })
}

/** What the model was sent in the request for the user message containing `text`. */
async function sentWith(text: string): Promise<string> {
  const reqs = await mock.requests()
  return reqs
    .map((r) => JSON.stringify(r.body?.messages ?? []))
    .filter((m) => m.includes(text))
    .join(' ')
}

function report(home: string, name: string, body: Record<string, unknown>): void {
  const dir = path.join(home, 'ide')
  fs.mkdirSync(dir, { recursive: true })
  fs.writeFileSync(path.join(dir, name), JSON.stringify({ editor: 'vscode', openFiles: [], updatedAt: Date.now(), ...body }))
}

test.beforeAll(async () => {
  mock = await startMock([
    { when: { structured: true }, reply: { kind: 'text', text: '{"title":"Organised"}' } },
    { when: {}, reply: { kind: 'text', text: 'OK, noted.' } },
  ])
  L = await launch({ mockUrl: mock.url })
  await engineReady(L.page)
  projectId = await addProject(L.page, L.project)
  for (const name of ['Alpha thread', 'Beta thread', 'Gamma thread']) {
    const r = await rpc(L.page, 'thread/start', { projectId, name, permissionMode: 'full-access' })
    ids[name] = r.thread.id
  }
})

test.afterAll(async () => {
  await L?.close()
  mock?.stop()
})

test('thread sections: create, file threads, collapse, reorder, rename, delete', async () => {
  const { page } = L
  const proj = projectBlock(page, 'project')
  await expect(row(proj, 'Alpha thread')).toBeVisible()

  // a section from the project's menu
  await projectMenu(page, 'project', 'New section…')
  await answer(page, 'New section', 'Bugs')
  const bugs = sectionBlock(page, 'Bugs')
  await expect(bugs).toBeVisible()
  await expect(bugs.locator('.count')).toHaveText('0')
  await expect(bugs).toContainText("use a thread's menu to move it here")

  // file a thread under it from the thread's menu
  await threadMenu(page, 'Alpha thread', 'Bugs')
  await expect(row(bugs, 'Alpha thread')).toBeVisible()
  await expect(bugs.locator('.count')).toHaveText('1')
  const bugsId = (await projects(page))[0].sections[0].id
  expect((await thread(page, ids['Alpha thread'])).sectionId).toBe(bugsId)
  // the menu marks where the thread is
  await row(page, 'Alpha thread').first().click({ button: 'right' })
  await expect(page.getByRole('menuitem', { name: '✓ Bugs' })).toBeVisible()
  await expect(page.getByRole('menuitem', { name: 'Remove from section' })).toBeVisible()
  await page.keyboard.press('Escape')

  // a new section straight from a thread's menu
  await threadMenu(page, 'Beta thread', 'New section…')
  await answer(page, 'New section', 'Ideas')
  const ideas = sectionBlock(page, 'Ideas')
  await expect(row(ideas, 'Beta thread')).toBeVisible()
  // unfiled threads stay in the project's plain list, above the sections
  await expect(row(proj, 'Gamma thread')).toBeVisible()
  await expect(row(bugs, 'Gamma thread')).toHaveCount(0)
  await expect(row(ideas, 'Gamma thread')).toHaveCount(0)
  await shoot(page, 'sections')

  // a duplicate name is refused, and nothing changes
  await projectMenu(page, 'project', 'New section…')
  await answer(page, 'New section', 'bugs')
  await expect(page.getByText('there is already a section named')).toBeVisible()
  expect((await projects(page))[0].sections.map((s: any) => s.name)).toEqual(['Bugs', 'Ideas'])

  // collapse hides the rows and is remembered
  const bugsHeader = bugs.locator('.thread-section-header')
  await bugsHeader.click()
  await expect(bugsHeader).toHaveAttribute('aria-expanded', 'false')
  await expect(row(bugs, 'Alpha thread')).toHaveCount(0)
  expect((await projects(page))[0].sections[0].collapsed).toBe(true)
  await bugsHeader.click()
  await expect(row(bugs, 'Alpha thread')).toBeVisible()

  // reorder and rename from the section's own menu
  await sectionMenu(page, 'Bugs', 'Move down')
  await expect.poll(async () => (await projects(page))[0].sections.map((s: any) => s.name)).toEqual(['Ideas', 'Bugs'])
  await expect(proj.locator('.thread-section').first()).toHaveAttribute('data-section', 'Ideas')
  await sectionMenu(page, 'Ideas', 'Rename section…')
  await answer(page, 'Rename section', 'Later')
  await expect(row(sectionBlock(page, 'Later'), 'Beta thread')).toBeVisible()

  // take a thread out, then undo puts it back
  await threadMenu(page, 'Alpha thread', 'Remove from section')
  await expect(row(sectionBlock(page, 'Bugs'), 'Alpha thread')).toHaveCount(0)
  await expect(row(proj, 'Alpha thread')).toBeVisible()
  await page.evaluate(() => (window as any).__odexStore.getState()) // focus stays in the app
  await threadMenu(page, 'Alpha thread', 'Bugs')
  await expect(row(sectionBlock(page, 'Bugs'), 'Alpha thread')).toBeVisible()

  // deleting a section keeps its threads: they return to the plain list
  await sectionMenu(page, 'Later', 'Delete section')
  await expect(sectionBlock(page, 'Later')).toHaveCount(0)
  await expect(row(proj, 'Beta thread')).toBeVisible()
  expect((await thread(page, ids['Beta thread'])).sectionId ?? null).toBeNull()
  expect((await thread(page, ids['Alpha thread'])).sectionId).toBe(bugsId)
})

test('a permanent worktree becomes a project of its own and can be deleted', async () => {
  const { page, project } = L
  await projectMenu(page, 'project', 'New permanent worktree…')
  const dlg = page.getByRole('dialog', { name: 'New permanent worktree' })
  const create = dlg.getByRole('button', { name: 'Create worktree' })
  await expect(create).toBeDisabled()
  // the checked-out branch cannot be used twice; a new name makes a new branch
  await dlg.getByLabel('Branch').fill('main')
  await expect(dlg).toContainText('checked out in the project folder')
  await dlg.getByLabel('Branch').fill('release/1.x')
  await expect(dlg).toContainText('A new branch is created.')
  await expect(dlg.getByLabel('Start from')).toContainText('main (current branch)')
  await shoot(page, 'worktree-dialog')
  await create.click()
  await expect(dlg).toHaveCount(0)

  const name = 'project (release/1.x)'
  const wtBlock = projectBlock(page, name)
  await expect(wtBlock).toBeVisible()
  await expect(wtBlock.getByLabel('Permanent worktree on release/1.x')).toBeVisible()
  const made = (await projects(page)).find((p: any) => p.name === name)
  expect(made.worktree.branch).toBe('release/1.x')
  expect(made.worktree.base).toBe('main')
  expect(made.trusted).toBe(true)
  const folder: string = made.folders[0]
  expect(fs.existsSync(path.join(folder, 'README.md'))).toBe(true)
  expect(git(['rev-parse', '--abbrev-ref', 'HEAD'], folder).trim()).toBe('release/1.x')
  await shoot(page, 'worktree-project')

  // its menu: no nested worktrees, and a delete entry of its own
  const header = wtBlock.locator('.sidebar-section-header')
  await header.hover()
  await header.locator('button[aria-label="Project actions"]').click()
  await expect(page.getByRole('menuitem', { name: 'Delete worktree…' })).toBeVisible()
  await expect(page.getByRole('menuitem', { name: 'New permanent worktree…' })).toHaveCount(0)
  await expect(page.getByRole('menuitem', { name: 'New thread in worktree' })).toHaveCount(0)
  await page.keyboard.press('Escape')

  // a thread in it works in the worktree folder
  const started = await rpc(page, 'thread/start', { projectId: made.id, name: 'Release notes', permissionMode: 'full-access' })
  expect(path.resolve(started.thread.cwd).toLowerCase()).toBe(path.resolve(folder).toLowerCase())
  expect(started.thread.worktree ?? null).toBeNull()
  await expect(row(wtBlock, 'Release notes')).toBeVisible()

  // an existing branch is refused when it is taken, with git's reason shown in the dialog
  await projectMenu(page, 'project', 'New permanent worktree…')
  await dlg.getByLabel('Branch').fill('release/1.x')
  await expect(dlg).toContainText('An existing branch')
  await dlg.getByRole('button', { name: 'Create worktree' }).click()
  await expect(dlg.getByRole('alert')).toBeVisible()
  await dlg.getByRole('button', { name: 'Cancel' }).click()
  await expect(dlg).toHaveCount(0)

  // deleting with uncommitted work asks twice
  fs.writeFileSync(path.join(folder, 'draft.txt'), 'not committed\n')
  await projectMenu(page, name, 'Delete worktree…')
  const confirm = page.getByRole('dialog', { name: 'Delete worktree' })
  await expect(confirm).toContainText('The branch release/1.x is kept')
  await confirm.getByRole('button', { name: 'Delete worktree' }).click()
  const second = page.getByRole('dialog', { name: 'Uncommitted changes' })
  await expect(second).toBeVisible()
  expect(fs.existsSync(folder)).toBe(true)
  await second.getByRole('button', { name: 'Discard and delete' }).click()
  await expect(wtBlock).toHaveCount(0)
  expect(fs.existsSync(folder)).toBe(false)
  expect(git(['branch', '--list', 'release/1.x'], project)).toContain('release/1.x')
  expect((await thread(page, started.thread.id)).archived).toBe(true)
  expect((await projects(page)).some((p: any) => p.name === name)).toBe(false)
})

test('/ide-context attaches what the editor shows, only while it is on', async () => {
  const { page, project, home } = L
  await row(page, 'Gamma thread').first().click()
  await expect(box(page)).toBeVisible()
  await expect(ideChip(page)).toHaveCount(0)

  // an editor with the project open starts reporting: the chip appears, off
  report(home, 'vscode-1.json', {
    workspaceFolders: [project],
    activeFile: path.join(project, 'main.py'),
    selection: { startLine: 1, endLine: 2, text: 'def add(a, b):\n    return a + b' },
    openFiles: [path.join(project, 'README.md')],
  })
  await page.evaluate(() => window.dispatchEvent(new Event('focus')))
  await expect(ideChip(page)).toHaveAttribute('aria-pressed', 'false')
  await expect(ideChip(page)).toHaveText('IDE')

  // off: the model is not told
  await box(page).fill('first question about the code')
  await box(page).press('Enter')
  await expect(page.getByText('OK, noted.').first()).toBeVisible()
  expect(await sentWith('first question about the code')).not.toContain('<ide_context>')

  // the slash command turns it on; the chip names the file and the selected lines
  await box(page).fill('/ide-context')
  await box(page).press('Escape')
  await box(page).press('Enter')
  await expect(ideChip(page)).toHaveAttribute('aria-pressed', 'true')
  await expect(ideChip(page)).toHaveText('main.py:1-2')
  expect((await thread(page, ids['Gamma thread'])).ideContext).toBe(true)
  await shoot(page, 'ide-context-on')

  await box(page).fill('second question about the selection')
  await box(page).press('Enter')
  await expect.poll(async () => await sentWith('second question about the selection')).toContain('<ide_context>')
  const sent = await sentWith('second question about the selection')
  expect(sent).toContain('Active file: main.py')
  expect(sent).toContain('Selection (lines 1-2)')
  expect(sent).toContain('return a + b')
  expect(sent).toContain('- README.md')
  // the transcript shows what was typed, not the attached context
  await expect(page.getByText('second question about the selection').first()).toBeVisible()
  await expect(page.getByText('<ide_context>')).toHaveCount(0)

  // the chip follows the editor
  report(home, 'vscode-1.json', { workspaceFolders: [project], activeFile: path.join(project, 'README.md') })
  await expect(ideChip(page)).toHaveText('README.md', { timeout: 15_000 })

  // clicking the chip turns it off again
  await ideChip(page).click()
  await expect(ideChip(page)).toHaveAttribute('aria-pressed', 'false')
  expect((await thread(page, ids['Gamma thread'])).ideContext).toBe(false)
  await box(page).fill('third question, context off')
  await box(page).press('Enter')
  await expect.poll(async () => await sentWith('third question, context off')).toContain('third question')
  // the new message goes out bare (the earlier one keeps the context it was sent with)
  const third = (await mock.requests()).map((r) => r.body?.messages ?? []).find((m: any[]) => JSON.stringify(m.at(-1) ?? '').includes('third question, context off'))
  expect(JSON.stringify(third.at(-1))).not.toContain('<ide_context>')

  // an editor that stopped reporting: the chip goes away while the feature is off
  report(home, 'vscode-1.json', { workspaceFolders: [project], activeFile: path.join(project, 'README.md'), updatedAt: Date.now() - 10 * 60_000 })
  await page.evaluate(() => window.dispatchEvent(new Event('focus')))
  await expect(ideChip(page)).toHaveCount(0)
  // ...and says so when the feature is on
  await rpc(page, 'thread/update', { threadId: ids['Gamma thread'], ideContext: true })
  await expect(ideChip(page)).toHaveText('No editor')
  await rpc(page, 'thread/update', { threadId: ids['Gamma thread'], ideContext: false })
})

import assert from 'node:assert/strict'
import { createRequire } from 'node:module'

const { chromium } = createRequire(
  process.env.LNBITS_CORE_PATH + '/package.json',
)('playwright')
const config = createRequire(import.meta.url)('../config.json')
const { BASE_URL: base, ADMIN_TOKEN: token, ENTRY_ID: id } = process.env
assert.equal(new URL(base).hostname, '127.0.0.1')
const browser = await chromium.launch()
const errors = []

async function visit(path, width, owner, exercise) {
  const context = await browser.newContext({
    viewport: { width, height: width === 390 ? 844 : 960 },
  })
  try {
    if (owner)
      await context.addCookies([
        { name: 'cookie_access_token', value: token, url: base },
        { name: 'is_lnbits_user_authorized', value: 'true', url: base },
      ])
    await context.route('**/*', (route) =>
      new URL(route.request().url()).origin === base
        ? route.continue()
        : route.abort(),
    )
    const page = await context.newPage()
    page.setDefaultTimeout(20000)
    await page.addInitScript(() => {
      if (window === window.top)
        localStorage.setItem('lnbits.disclaimerShown', 'true')
    })
    page.on('pageerror', (err) => errors.push(err.message))
    page.on('console', (msg) => {
      if (/content security policy|violates.*directive/i.test(msg.text()))
        errors.push(msg.text())
    })
    await page.goto(base + path + '?dark=' + (width === 390))
    const frame = page.frameLocator('iframe.wasm-extension-frame')
    await exercise(frame, width, page)
    await frame
      .locator('body')
      .evaluate(() => document.fonts.ready.then(() => true))
    assert.ok(
      await frame
        .locator('html')
        .evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
      'Horizontal overflow at ' + width,
    )
    assert.equal(await frame.getByRole('alert').count(), 0)
    if (process.env.SCREENSHOTS)
      await page.screenshot({
        path: 'dist/' + (owner ? 'owner' : 'public') + '-' + width + '.png',
      })
  } finally {
    await context.close()
  }
}

async function management(frame, width) {
  await frame.getByText('Fixture', { exact: true }).first().waitFor()
  await frame
    .getByRole('button', { name: 'Pause', exact: true })
    .first()
    .click()
  await frame
    .getByRole('button', { name: 'Resume', exact: true })
    .first()
    .click()
  await frame
    .getByRole('button', { name: 'Pause', exact: true })
    .first()
    .waitFor()
  await frame.getByRole('button', { name: 'Edit', exact: true }).click()
  await frame.getByRole('button', { name: 'Add switch' }).click()
  await frame.getByRole('heading', { name: 'Switch 3', exact: true }).waitFor()
  await frame.getByRole('button', { name: 'Remove switch' }).last().click()
  await frame.getByLabel('Description').fill('Browser test ' + width)
  if (width === 390)
    await frame.getByLabel('Activation password').fill('fake-browser-pass')
  await frame.getByRole('button', { name: 'Save', exact: true }).click()
  await frame.getByText('Browser test ' + width, { exact: true }).waitFor()
}

async function customer(frame, width) {
  await frame.getByLabel('Select a pin').selectOption('5')
  await frame.getByText('5 SAT · 150 ms', { exact: true }).waitFor()
  if (width === 390)
    await frame.getByLabel('Activation password').fill('fake-browser-pass')
  else {
    await frame.getByText(/lnurlp:.*pin=5/).waitFor()
    await frame.locator('canvas').first().waitFor()
  }
  await frame.getByLabel('Amount (sats)').fill('10')
  await frame.getByText('Fixture', { exact: true }).first().waitFor()
  await frame.getByRole('button', { name: 'Create invoice' }).click()
  await frame.getByRole('heading', { name: 'pending', exact: true }).waitFor()
  await frame.locator('.qr canvas').first().waitFor()
}

try {
  for (const width of [1440, 390]) {
    const prefix = '/ext/' + config.id
    await visit(prefix, width, true, management)
    const poll = await fetch(base + '/api/v1/ext/switchboard/poll/' + id, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        token: process.env.SIM_TOKEN,
        sequence: width === 390 ? 2 : 1,
      }),
    })
    assert.deepEqual(await poll.json(), {
      sequence: width === 390 ? 2 : 1,
      command: null,
    })
    if (config.ui_routes.some((route) => route.path.includes('/p/')))
      await visit(prefix + '/p/' + id, width, false, customer)
  }
  assert.deepEqual(errors, [])
  console.log('Verified desktop and mobile LNbits frames', config.id)
} finally {
  await browser.close()
}

'use strict'
const { h, ref, createApp } = Vue
const { call, request, followTheme } = window.portBridge
const origin = new URL(location.href).origin
const page = ref({}),
  busy = ref(false),
  error = ref(''),
  result = ref(null)
const view = ref('loading'),
  offset = ref(0),
  search = ref(''),
  draft = ref(null),
  checkout = ref({}),
  pair = ref(null),
  deleting = ref('')
let key, timer
const url = (id) => origin + '/ext/switchboard/p/' + id
const api = (route) => origin + '/api/v1/ext/switchboard' + route
const card = (...children) => h('section', children)
const note = (text) => h('p', text)
const heading = (text) => h('h2', text)
const qr = (value) =>
  h('div', { class: 'qr' }, [
    h(QrcodeVue.default, { value, size: 228, level: 'M' }),
  ])
const details = (title, ...children) =>
  h('details', [h('summary', title), ...children])
async function run(fn) {
  if (busy.value) return
  busy.value = true
  error.value = ''
  try {
    await fn()
  } catch (e) {
    error.value = e.message || 'Operation failed'
  } finally {
    busy.value = false
  }
}
const button = (label, fn) =>
  h(
    'button',
    { type: 'button', disabled: busy.value, onClick: () => run(fn) },
    label,
  )
const link = (url, caption) =>
  button(caption, () => request({ action: 'navigation.open_new_tab', url }))
function field(state, name, label, type = 'text', extra = {}) {
  return h('label', [
    label,
    h('input', {
      name,
      type,
      value: state[name],
      checked: state[name] === true,
      autocomplete: 'off',
      ...extra,
      onInput: ({ target }) => {
        state[name] =
          type === 'checkbox'
            ? target.checked
            : type === 'number'
              ? target.valueAsNumber
              : target.value
      },
    }),
  ])
}
async function reload() {
  page.value = await call('/dashboard?offset=' + offset.value)
}
async function manage(action, e, body = {}) {
  const response = await call('/manage', 'POST', {
    id: e.id,
    revision: e.revision,
    action,
    ...body,
  })
  pair.value = action === 'pair' ? { id: e.id, token: response.token } : null
  deleting.value = ''
  await reload()
}
const newPin = (pin = 17) => ({
  pin,
  amount: 10,
  duration: 500,
  label: '',
  variable: false,
  comment: false,
})
function edit(e) {
  draft.value = e
    ? JSON.parse(JSON.stringify(e))
    : {
        currency: 'SAT',
        wallet: page.value.wallets[0]?.id,
        disposable: true,
        switches: [newPin()],
      }
}
const hex = (data) =>
  Array.from(new Uint8Array(data), (b) => b.toString(16).padStart(2, '0')).join(
    '',
  )
async function proof(password, salt) {
  const encoder = new TextEncoder()
  const key = await crypto.subtle.importKey(
    'raw',
    encoder.encode(password.trim()),
    'PBKDF2',
    false,
    ['deriveBits'],
  )
  return crypto.subtle.deriveBits(
    {
      name: 'PBKDF2',
      hash: 'SHA-256',
      salt: encoder.encode(salt),
      iterations: 600000,
    },
    key,
    256,
  )
}
async function save() {
  const {
    id,
    title,
    description,
    wallet,
    currency,
    disposable,
    switches,
    password,
    removePassword,
  } = draft.value
  const body = {
    origin,
    title,
    description,
    wallet,
    currency,
    disposable,
    switches,
    removePassword,
  }
  if (password?.trim()) {
    if (removePassword) throw new Error('Uncheck Remove password first.')
    body.salt = hex(crypto.getRandomValues(new Uint8Array(32)))
    body.passwordHash = hex(
      await crypto.subtle.digest('SHA-256', await proof(password, body.salt)),
    )
  }
  await manage(id ? 'edit' : 'create', draft.value, body)
  draft.value = null
}
function editor(d) {
  return card(
    heading(d.id ? 'Edit device' : 'New device'),
    h('div', { class: 'fields' }, [
      field(d, 'title', 'Title'),
      field(d, 'description', 'Description'),
      h('label', [
        'Wallet',
        h(
          'select',
          {
            name: 'wallet',
            value: d.wallet,
            onChange: (e) => (d.wallet = e.target.value),
          },
          page.value.wallets.map((w) => h('option', { value: w.id }, w.name)),
        ),
      ]),
      field(d, 'currency', 'Currency (SAT or fiat)'),
      field(
        d,
        'password',
        d.protected ? 'Change password' : 'Activation password (optional)',
        'password',
      ),
      d.protected && field(d, 'removePassword', 'Remove password', 'checkbox'),
      field(d, 'disposable', 'Disposable LNURL', 'checkbox'),
    ]),
    note(
      'Use a unique, random password. Protected devices use web checkout only. Editing a device cancels undelivered commands.',
    ),
    ...d.switches.map((p, i) =>
      h('article', { key: i }, [
        heading('Switch ' + (i + 1)),
        h('div', { class: 'fields' }, [
          field(p, 'pin', 'GPIO pin', 'number', { min: 0, max: 255 }),
          field(p, 'label', 'Label'),
          field(p, 'amount', 'Amount (' + d.currency + ')', 'number', {
            min: 0.01,
            step: 0.01,
          }),
          field(p, 'duration', 'Duration (ms)', 'number', {
            min: 1,
            max: 3600000,
          }),
          field(p, 'variable', 'Variable duration', 'checkbox'),
          field(p, 'comment', 'Allow comments', 'checkbox'),
        ]),
        d.switches.length > 1 &&
          button('Remove switch', () => d.switches.splice(i, 1)),
      ]),
    ),
    button('Add switch', () => d.switches.push(newPin(d.switches.length))),
    button(d.id ? 'Save' : 'Create', save),
    button('Cancel', () => (draft.value = null)),
  )
}
function lnurl(id, p) {
  const uri = api('/lnurl/' + id + '?pin=' + p.pin).replace(
    /^https?:/,
    'lnurlp:',
  )
  return [qr(uri), note(uri)]
}
function entry(e) {
  return h('section', { key: e.id }, [
    heading(e.title),
    note(e.description),
    note(
      e.active
        ? e.lastSeen
          ? 'Last poll · ' + new Date(e.lastSeen * 1000).toLocaleString()
          : 'Waiting for device'
        : 'Paused',
    ),
    button('Edit', () => edit(e)),
    button(e.active ? 'Pause' : 'Resume', () => manage('toggle', e)),
    link(url(e.id), 'Public page'),
    details('Share QR', qr(url(e.id)), note(url(e.id))),
    details(
      'Pair simulator',
      note(
        'Pairing replaces the old token and cancels outstanding commands. Save the new token now. It cannot be retrieved again.',
      ),
      note(api('/poll/' + e.id)),
      button('Generate new token', () => manage('pair', e)),
      pair.value?.id === e.id && [
        note(pair.value.token),
        button('Hide token', () => (pair.value = null)),
      ],
    ),
    ...e.switches.map((p) =>
      h('article', { key: p.pin }, [
        h('strong', label(p)),
        note(
          p.amount +
            ' ' +
            e.currency +
            ' · ' +
            p.duration +
            ' ms' +
            (p.variable ? ' per base payment' : ''),
        ),
        !e.protected && details('LNURL Pay', ...lnurl(e.id, p)),
        e.active &&
          button('Trigger pin ' + p.pin, () =>
            manage('trigger', e, { pin: p.pin, trigger: e.trigger }),
          ),
      ]),
    ),
    deleting.value === e.id
      ? [
          button('Confirm deletion', () => manage('delete', e)),
          button('Cancel', () => (deleting.value = '')),
        ]
      : button('Delete', () => (deleting.value = e.id)),
  ])
}
function owner() {
  const { entries, orders } = page.value
  const visible = entries.filter((e) =>
    e.title.toLowerCase().includes(search.value.toLowerCase()),
  )
  return [
    draft.value ? editor(draft.value) : button('New device', () => edit()),
    button('Refresh', reload),
    offset.value > 0 &&
      button('Previous', () => {
        offset.value -= 100
        return reload()
      }),
    page.value.more &&
      button('Next', () => {
        offset.value += 100
        return reload()
      }),
    card(
      heading('Bitcoin switches'),
      field(search, 'value', 'Search this page', 'search'),
      button('Export CSV', () =>
        request({
          action: 'ui.download_csv',
          filename: 'switchboard.csv',
          columns: [
            'Device',
            'Pin',
            'Label',
            'Amount',
            'Currency',
            'Duration (ms)',
          ],
          rows: visible.flatMap((e) =>
            e.switches.map((p) => [
              e.title,
              p.pin,
              p.label,
              p.amount,
              e.currency,
              p.duration,
            ]),
          ),
        }),
      ),
    ),
    ...visible.map(entry),
    orders.length > 0 &&
      card(
        heading('Activity'),
        ...orders.map((o) =>
          h('article', { key: o.id }, [
            h(
              'strong',
              'Pin ' + o.details.pin + ' · ' + o.details.duration + ' ms',
            ),
            note(
              [o.status, o.amount && o.amount + ' sats', o.delivery]
                .filter(Boolean)
                .join(' · '),
            ),
            note(o.details.comment),
            note(o.id),
            o.status === 'pending' &&
              button('Check payment', () => manage('recover', o)),
            o.status === 'issuing' &&
              note('Issuance uncertain. Reconcile this invoice manually.'),
          ]),
        ),
      ),
  ]
}
async function poll() {
  clearTimeout(timer)
  page.value = await call('/receipt/' + key)
  if (page.value.status === 'pending' || page.value.delivery === 'queued')
    timer = setTimeout(() => run(poll), 3000)
}
async function order() {
  const { password, ...data } = checkout.value
  if (page.value.protected) {
    if (!password?.trim()) throw new Error('Enter the activation password.')
    data.proof = hex(await proof(password, page.value.salt))
  }
  result.value = await call('/submit/' + key, 'POST', data)
  checkout.value = {}
  key = result.value.id
  view.value = 'receipt'
  page.value = { status: 'pending' }
  await poll()
}
function receipt() {
  const p = page.value,
    invoice = p.pr || result.value?.pr
  return card(
    heading(p.status || 'Checking payment'),
    p.confirmation && note(p.confirmation),
    p.delivery && note('Device delivery · ' + p.delivery),
    p.delivery &&
      p.delivery !== 'confirmed' &&
      note('If delivery is uncertain, contact the owner before paying again.'),
    p.status === 'pending' &&
      invoice && [qr(invoice), details('Invoice', note(invoice))],
    button('Check payment', poll),
    result.value && [
      note('Save this receipt link'),
      note(result.value.successAction.url),
    ],
  )
}
function label(p) {
  return 'Pin ' + p.pin + (p.label ? ' · ' + p.label : '')
}
async function select(pin) {
  page.value = await call('/view/' + key + '?pin=' + pin)
  checkout.value = { pin, sats: page.value.minimum }
}
function customerPage() {
  const p = page.value,
    c = checkout.value
  const choice = p.switches.find((s) => s.pin === c.pin)
  return [
    card(
      heading(p.title),
      note(p.description),
      h('label', [
        'Select a pin',
        h(
          'select',
          {
            value: c.pin,
            onChange: (e) => run(() => select(Number(e.target.value))),
          },
          p.switches.map((s) => h('option', { value: s.pin }, label(s))),
        ),
      ]),
      choice && [
        note(
          choice.amount + ' ' + p.currency + ' · ' + choice.duration + ' ms',
        ),
        !p.protected && lnurl(key, choice),
        !p.online && note('Device offline'),
        button('Refresh', () => select(c.pin)),
        choice.variable
          ? field(c, 'sats', 'Amount (sats)', 'number', {
              min: p.minimum,
              max: p.maximum,
            })
          : note(c.sats + ' sats'),
        choice.comment && field(c, 'comment', 'Comment'),
        p.protected && field(c, 'password', 'Activation password', 'password'),
        p.online && button('Create invoice', order),
      ],
    ),
  ]
}
createApp({
  render: () =>
    h('main', [
      h('small', 'LNbits · Simulator only'),
      h('h1', 'Switchboard'),
      error.value && h('aside', { role: 'alert' }, error.value),
      view.value === 'loading'
        ? note('Connecting…')
        : view.value === 'owner'
          ? owner()
          : view.value === 'receipt'
            ? receipt()
            : customerPage(),
    ]),
})
  .use(Quasar)
  .mount('#app')
run(async () => {
  const context = await followTheme()
  key = context.routeParams?.receipt || context.routeParams?.id
  if (context.public && context.routeParams?.receipt) {
    view.value = 'receipt'
    await poll()
    return
  }
  if (context.public) {
    const initial = await call('/view/' + key)
    await select(initial.switches[0].pin)
  } else await reload()
  view.value = context.public ? 'public' : 'owner'
})

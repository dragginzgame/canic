import { AnonymousIdentity, HttpAgent } from '@icp-sdk/core/agent';
import { Principal } from '@icp-sdk/core/principal';
import { createCodec } from 'wire-runtime';
import { type Schema, bytesToUlid, hex, requestForm, revive, signatureType, tupleItems } from './form';
import { type MethodInfo, canisterDeclarations, methodDeclarations } from './types';

type Types = Record<string, Schema>;
type Endpoint = { id: string; schemas: Types; request: any; response: any };
type Row = MethodInfo & { rust?: string };

const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;
function el<K extends keyof HTMLElementTagNameMap>(tag: K, props: Record<string, unknown> = {}, ...children: (Node | string)[]) {
  const node: HTMLElementTagNameMap[K] = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}

const actorNav = $('actors');
const search = $<HTMLInputElement>('search');
const modeChips = $('mode');
const methodList = $<HTMLUListElement>('methods');
const methodLinks = $('method-links');
const notice = $('notice');
const idInput = $<HTMLInputElement>('id');
const application = $<HTMLAnchorElement>('application');

const data = await (await fetch('/console.json')).json();
if (Number.isInteger(data.app_port) && data.app_port > 0 && data.app_port <= 65535) {
  application.href = 'http://localhost:' + data.app_port + '/';
  application.hidden = false;
}
let connection = data.connection;
const methods: Record<string, any[]> = data.methods ?? {};
let inventory: Record<string, Record<string, any>> = data.contracts ?? {};
const imported = new Map<string, Map<string, Endpoint>>();
// Target principals typed by hand, per canister: shards and other children have no fleet slot.
const targets = new Map<string, string>();
let current = '';
let mode = '';
let rows: Row[] = [];

function actorNames() {
  return Array.from(new Set([...Object.keys(methods), ...Object.keys(connection?.canisters ?? {}), ...Object.keys(inventory), ...imported.keys()])).sort();
}

function schemaFor(actor: string, name: string): Endpoint | undefined {
  const loose = imported.get(actor)?.get(name);
  if (loose) return loose;
  const m = inventory[actor]?.[name];
  if (!m) return;
  const { Root: Request, ...inputs } = m.request.schema;
  const { Root: Response, ...outputs } = m.reply.schema;
  return { id: m.id, schemas: { ...inputs, ...outputs, Request, Response }, request: m.request_limits, response: m.reply_limits };
}

function metadata(m: Endpoint) {
  return { id: m.id, request: { k: 'ref', name: 'Request' }, response: { k: 'ref', name: 'Response' },
    requestBytes: m.request.bytes, responseBytes: m.response.bytes,
    requestNodes: m.request.nodes, responseNodes: m.response.nodes,
    requestDepth: m.request.depth, responseDepth: m.response.depth };
}

function agentConfig(c: any) {
  const gateway = new URL(c.gateway);
  if (gateway.protocol !== 'http:' || !['localhost', '127.0.0.1', '[::1]'].includes(gateway.hostname)
      || gateway.username || gateway.password || gateway.pathname !== '/' || gateway.search || gateway.hash)
    throw Error('Select a local simulator gateway.');
  const key = c.root_key;
  const bytes = typeof key === 'string' && /^(?:[a-f\d]{2})+$/i.test(key) ? Uint8Array.from(key.match(/../g)!, b => parseInt(b, 16))
    : Array.isArray(key) && key.every(b => Number.isInteger(b) && b >= 0 && b <= 255) ? Uint8Array.from(key) : null;
  if (!bytes?.length) throw Error('Connection needs a pinned root key.');
  return { host: gateway.origin, rootKey: bytes, shouldFetchRootKey: false, retryTimes: 0 };
}

// Most endpoints take and return a one-element tuple; the form shows that element and the call wraps it.
const root = (s: Schema | undefined, types: Types): Schema | undefined => (s?.k === 'ref' && types[s.name!] ? root(types[s.name!], types) : s);
const single = (s: Schema | undefined) => !!s && (s.k === 'tuple' || s.k === 'extension-tuple') && tupleItems(s).length === 1;
const inner = (s: Schema, types: Types) => { const r = root(s, types)!; return single(r) ? tupleItems(r)[0] : s; };

// Replies use the tags the JSON editor accepts, so a reply can be pasted back as a request.
const isByteList = (v: unknown): v is number[] =>
  Array.isArray(v) && v.length === 16 && v.every(b => Number.isInteger(b) && b >= 0 && b < 256);
function replace(_key: string, value: unknown): unknown {
  if (typeof value === 'bigint') return `${value}n`;
  if (value instanceof Uint8Array) {
    if (value.length === 16) return { $ulidBytes: bytesToUlid(value) };
    if (value.length === 10 || value.length === 29) return { $hex: hex(value), _principal: Principal.fromUint8Array(value).toText() };
    return { $hex: hex(value) };
  }
  if (isByteList(value)) return { $ulid: bytesToUlid(value) };
  return value;
}
const pretty = (v: unknown) => JSON.stringify(v, replace, 2);
const compact = (v: unknown) => JSON.stringify(v, replace);

/** Syntax-highlighted JSON as DOM nodes. */
function highlight(json: string): Node[] {
  const out: Node[] = [];
  const token = /("(?:\\.|[^"\\])*")(\s*:)?|\b(true|false|null)\b|(-?\d+(?:\.\d+)?)/g;
  let last = 0;
  for (const m of json.matchAll(token)) {
    out.push(document.createTextNode(json.slice(last, m.index)));
    const cls = m[2] ? 'j-key' : m[1] ? 'j-str' : m[3] ? 'j-lit' : 'j-num';
    out.push(el('span', { className: cls, textContent: m[1] ?? m[0] }));
    if (m[2]) out.push(document.createTextNode(m[2]));
    last = m.index! + m[0].length;
  }
  out.push(document.createTextNode(json.slice(last)));
  return out;
}

function errorText(error: unknown) {
  const text = error instanceof Error ? error.message : String(error);
  if (/authori[sz]ation|unauthenticated/i.test(text)) return `This endpoint needs a signed caller; the console calls anonymously.\n${text}`;
  if (text === 'wire value') return "The request doesn't match the endpoint's input type (wire value).";
  return text;
}

// Call history: the last 50 attempts in this tab, 4,096 characters per request and outcome.
const historyList = $<HTMLOListElement>('history-list');
const clearHistory = $<HTMLButtonElement>('clear-history');
function updateHistoryCount() {
  $('history-count').textContent = String(historyList.childElementCount);
  clearHistory.disabled = historyList.childElementCount === 0;
}
function resetHistory() {
  historyList.replaceChildren();
  updateHistoryCount();
}
clearHistory.onclick = resetHistory;
function beginCall(actor: string, name: string, callMode: string, target: string) {
  const label = `${new Date().toLocaleTimeString()} · ${actor}.${name} · ${callMode}`;
  const title = el('summary', {}, `${label} · Pending`);
  const entry = el('div', { className: 'entry' }, el('code', {}, target));
  const item = el('li', { className: 'pending' }, el('details', {}, title, entry));
  historyList.prepend(item);
  if (historyList.childElementCount > 50) historyList.lastElementChild!.remove();
  updateHistoryCount();
  const detail = (caption: string, text: string) =>
    entry.append(el('strong', {}, caption), el('pre', {}, text.length > 4096 ? text.slice(0, 4096) + '…' : text));
  return {
    request(value: unknown) { detail('Request', pretty(value)); },
    finish(status: string, text: string) {
      title.textContent = `${label} · ${status}`;
      item.className = status === 'Reply' ? '' : 'error';
      detail(status, text);
    },
  };
}

function copyButton(label: string, text: () => string) {
  const button = el('button', { textContent: label });
  button.onclick = async () => {
    try {
      await navigator.clipboard.writeText(text());
      button.textContent = 'Copied';
      setTimeout(() => { button.textContent = label; }, 1500);
    } catch {
      notice.textContent = 'Clipboard access failed. Select the declaration or use Download.';
    }
  };
  return button;
}

function targetFor(actor: string) {
  return targets.get(actor) ?? connection?.canisters?.[actor] ?? '';
}
idInput.oninput = () => {
  const value = idInput.value.trim();
  if (value && value !== connection?.canisters?.[current]) targets.set(current, value);
  else targets.delete(current);
  idInput.classList.toggle('edited', targets.has(current));
};

function methodCard(actor: string, row: Row) {
  const m = schemaFor(actor, row.name);
  const types = m?.schemas ?? {};
  const request = m && root(types.Request, types);
  const params = (!request ? '' : request.k === 'tuple' || request.k === 'extension-tuple'
    ? tupleItems(request).map(s => signatureType(s, types)).join(', ') : signatureType(request, types)).replace(/^\(\)$/, '');
  const signature = m ? `(${params}) → ${signatureType(inner(types.Response, types), types)}` : row.rust ?? '';
  const card = el('details', { className: 'method' },
    el('summary', {}, el('span', { className: 'name' }, row.name), el('span', { className: 'sig' }, signature),
      el('span', { className: `badge ${row.mode}` }, row.mode.replace('_', ' '))));
  card.addEventListener('toggle', () => {
    if (card.open && card.children.length === 1) card.append(methodBody(actor, row, m));
  });
  return card;
}

function methodBody(actor: string, row: Row, m: Endpoint | undefined) {
  const body = el('div', { className: 'body' });
  if (row.name === 'canic_db_browse') {
    body.append(el('p', {}, 'Open the application’s signed Explorer to browse exposed database rows.'));
    return body;
  }
  if (!m) {
    body.append(el('p', {}, 'Load this endpoint’s Wire manifest, or the app’s contracts.json, to build its request.'));
    return body;
  }
  const types = m.schemas;
  const wrapRequest = single(root(types.Request, types));
  const unwrapReply = single(root(types.Response, types));
  let form: { el: HTMLElement; read(): unknown };
  try {
    form = requestForm(inner(types.Request, types), types);
  } catch (error) {
    form = { el: el('em', {}, errorText(error)), read: () => { throw error; } };
  }
  const json = el('textarea', { rows: 4, hidden: true, spellcheck: false });
  const jsonBox = el('input', { type: 'checkbox' });
  jsonBox.onchange = () => {
    if (jsonBox.checked) try { json.value = compact(form.read()); } catch { json.value = 'null'; }
    json.hidden = !jsonBox.checked;
    form.el.hidden = jsonBox.checked;
  };
  let local = true;
  try { agentConfig(connection); } catch { local = false; }
  const known = ['query', 'composite_query', 'update'].includes(row.mode);
  const callable = local && known;
  const button = el('button', { className: `btn ${row.mode}`, disabled: !callable,
    title: local ? '' : 'Load a local fleet connection with a pinned gateway and root key to send calls.',
    textContent: !local ? 'No local gateway' : row.mode === 'update' ? 'Send anonymous update' : known ? 'Run anonymous query' : 'Unknown call mode' });
  const chip = el('span', { className: 'chip' });
  const elapsed = el('span', { className: 'elapsed' });
  const pre = el('pre');
  const result = el('div', { className: 'result' }, el('div', { className: 'result-head' }, chip, elapsed), pre);
  const show = (state: 'ok' | 'err' | 'wait', label: string, text: string | Node[]) => {
    result.className = state === 'err' && typeof text === 'string' ? 'result shown error' : 'result shown';
    chip.className = `chip ${state}`;
    chip.textContent = label;
    pre.replaceChildren(...(typeof text === 'string' ? [text] : text));
  };

  button.onclick = async () => {
    let value: unknown;
    try {
      value = jsonBox.checked ? JSON.parse(json.value, revive) : form.read();
    } catch (error) {
      elapsed.textContent = '';
      return show('err', 'Invalid input', errorText(error));
    }
    const target = targetFor(actor).trim();
    let id: Principal;
    try {
      id = Principal.fromText(target);
    } catch {
      return show('err', 'No target', 'Enter the canister principal under Canister ID.');
    }
    const record = beginCall(actor, row.name, row.mode, target);
    record.request(value);
    show('wait', 'Waiting…', '');
    elapsed.textContent = '';
    button.disabled = true;
    const start = performance.now();
    try {
      const codec = createCodec(metadata(m), types);
      const arg = codec.encodeRequest(wrapRequest ? [value] : value);
      const agent = await HttpAgent.create({ ...agentConfig(connection), identity: new AnonymousIdentity() });
      let bytes;
      if (row.mode === 'update') bytes = (await agent.update(id, { methodName: row.name, arg })).reply;
      else {
        const reply = await agent.query(id, { methodName: row.name, arg });
        if (reply.status !== 'replied') throw Error(`reject ${reply.reject_code}: ${reply.reject_message}`);
        bytes = reply.reply.arg;
      }
      const decoded = codec.decodeResponse(new Uint8Array(bytes));
      const reply = unwrapReply ? (decoded as unknown[])[0] : decoded;
      const tagged = reply as { err?: { tag?: string } } | null;
      const label = tagged && typeof tagged === 'object' && 'err' in tagged ? `Err${tagged.err?.tag ? ` · ${tagged.err.tag}` : ''}` : 'Ok';
      show(label === 'Ok' ? 'ok' : 'err', label, highlight(pretty(reply)));
      record.finish('Reply', pretty(reply));
    } catch (error) {
      show('err', 'Rejected', errorText(error));
      record.finish('Error', errorText(error));
    } finally {
      elapsed.textContent = `${((performance.now() - start) / 1000).toFixed(3)} s`;
      button.disabled = !callable;
    }
  };

  const code = el('pre', { className: 'ts-code' });
  const declaration = () => code.textContent || (code.textContent = methodDeclarations(actor, row));
  const tsView = el('details', { className: 'ts' }, el('summary', {}, 'TypeScript'), code, copyButton('Copy TypeScript', declaration));
  tsView.ontoggle = () => { if (tsView.open) declaration(); };

  body.append(form.el, json,
    el('div', { className: 'actions' }, button, el('label', { className: 'json-toggle' }, jsonBox, ' edit as JSON')),
    result, tsView);
  return body;
}

function filter() {
  const term = search.value.trim().toLowerCase();
  const matches = (node: HTMLElement) => node.dataset.name!.toLowerCase().includes(term)
    && (!mode || node.dataset.mode === mode || (mode === 'query' && node.dataset.mode === 'composite_query'));
  let visible = 0;
  for (const node of methodList.children as HTMLCollectionOf<HTMLElement>) if (!(node.hidden = !matches(node))) visible++;
  for (const node of methodLinks.children as HTMLCollectionOf<HTMLElement>) node.hidden = !matches(node);
  $('no-matches').hidden = rows.length === 0 || visible > 0;
}
search.oninput = filter;
for (const chip of modeChips.children as HTMLCollectionOf<HTMLButtonElement>) {
  chip.onclick = () => {
    mode = chip.dataset.mode!;
    for (const other of modeChips.children) other.classList.toggle('active', other === chip);
    filter();
  };
}

function rowsFor(actor: string): Row[] {
  const exports = new Map<string, Row>();
  for (const e of methods[actor] ?? []) exports.set(e.name, { name: e.name, mode: e.mode, access: 'application-defined', rust: e.argument && e.reply ? `${e.argument} → ${e.reply}` : '' });
  for (const [name, e] of Object.entries<any>(inventory[actor] ?? {})) if (!exports.has(name)) exports.set(name, { name, mode: e.mode, access: 'application-defined' });
  for (const name of imported.get(actor)?.keys() ?? []) if (!exports.has(name)) exports.set(name, { name, mode: 'unknown', access: 'application-defined' });
  return [...exports.values()].sort((a, b) => a.name.localeCompare(b.name))
    .map(row => ({ ...row, schemas: schemaFor(actor, row.name)?.schemas }));
}

function names() {
  const all = actorNames();
  if (!all.includes(current)) current = all.includes('user_hub') ? 'user_hub' : all[0] ?? '';
  actorNav.replaceChildren(...all.map(name => {
    const button = el('button', {}, name, el('span', { className: 'count' }, String(rowsFor(name).length)));
    button.dataset.name = name;
    button.onclick = () => { current = name; render(); };
    return button;
  }));
  render();
}

function render() {
  for (const b of actorNav.children as HTMLCollectionOf<HTMLElement>) b.classList.toggle('active', b.dataset.name === current);
  $('fleet').textContent = [connection?.app, connection?.fleet].filter(Boolean).join(' / ');
  idInput.value = targetFor(current);
  idInput.placeholder = current ? 'principal of this canister' : '';
  idInput.classList.toggle('edited', targets.has(current));
  $('canister-title').textContent = current;
  rows = rowsFor(current);
  typesCode.textContent = '';
  if (!typesPanel.hidden) declarations();
  methodList.replaceChildren(...rows.map(row => {
    const item = el('li', { id: `method-${row.name}` }, methodCard(current, row));
    item.dataset.name = row.name;
    item.dataset.mode = row.mode;
    return item;
  }));
  methodLinks.replaceChildren(...rows.map(row => {
    const link = el('a', { href: `#method-${row.name}`, className: row.schemas ? '' : 'unknown',
      title: row.schemas ? row.mode : `${row.mode} · no Wire manifest loaded` }, el('span', { className: `mode-dot ${row.mode}` }), row.name);
    link.dataset.name = row.name;
    link.dataset.mode = row.mode;
    link.onclick = () => { ($(`method-${row.name}`).firstElementChild as HTMLDetailsElement).open = true; };
    return link;
  }));
  for (const chip of modeChips.children as HTMLCollectionOf<HTMLElement>) {
    const m = chip.dataset.mode!;
    chip.querySelector('.n')!.textContent = String(rows.filter(r => !m || r.mode === m || (m === 'query' && r.mode === 'composite_query')).length);
  }
  const loaded = rows.filter(r => r.schemas).length;
  notice.className = '';
  notice.textContent = !rows.length ? 'Load Wire contracts to inspect endpoints.'
    : loaded < rows.length ? `${rows.length - loaded} of ${rows.length} endpoints have no Wire manifest; load the app’s contracts.json to build their requests. Calls use the anonymous identity.`
      : 'Calls use the browser’s anonymous identity. Endpoints that need a signed caller refuse them; use the application for signed calls.';
  filter();
}

// The current canister's declarations: shown, copied or saved as <canister>.ts.
const typesPanel = $('types-panel');
const typesCode = $('types-code');
const typesButton = $<HTMLButtonElement>('show-types');
const declarations = () => typesCode.textContent || (typesCode.textContent = canisterDeclarations(current, rows));
typesButton.onclick = () => {
  typesPanel.hidden = !typesPanel.hidden;
  typesButton.classList.toggle('active', !typesPanel.hidden);
  if (!typesPanel.hidden) declarations();
};
$('copy-types').replaceWith(copyButton('Copy', declarations));
$<HTMLButtonElement>('download-types').onclick = () => {
  const url = URL.createObjectURL(new Blob([declarations()], { type: 'text/plain' }));
  el('a', { href: url, download: `${current}.ts` }).click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
};

// Gateway status in the header.
async function checkStatus() {
  const status = $('status');
  let gateway: string | undefined;
  try { gateway = agentConfig(connection).host; } catch { /* no pinned local gateway */ }
  const up = gateway ? await fetch(gateway + '/api/v2/status').then(r => r.ok).catch(() => false) : false;
  status.className = up ? 'up' : 'down';
  $('status-text').textContent = !gateway ? 'no local gateway' : up ? `fleet up · ${new URL(gateway).host}` : `fleet offline · ${new URL(gateway).host}`;
}
checkStatus();
setInterval(checkStatus, 5000);

function load(id: string, receive: (value: any) => void) {
  const input = $<HTMLInputElement>(id);
  input.onchange = async () => {
    try {
      for (const f of input.files ?? []) {
        if (f.size > 16 * 1024 * 1024) throw Error('File exceeds 16 MiB.');
        receive(JSON.parse(await f.text()));
      }
      names();
    } catch (e) {
      notice.className = 'error';
      notice.textContent = String(e);
    }
    input.value = '';
  };
}
load('connection', c => {
  agentConfig(c);
  if (!c.canisters || typeof c.canisters !== 'object') throw Error('Missing canister map.');
  for (const p of Object.values(c.canisters)) Principal.fromText(String(p));
  const sameFleet = c.app === connection?.app && c.fleet === connection?.fleet
    && c.gateway === connection?.gateway && String(c.root_key) === String(connection?.root_key)
    && Object.keys({ ...connection?.canisters, ...c.canisters }).every(slot => c.canisters[slot] === connection?.canisters?.[slot]);
  connection = c;
  checkStatus();
  if (sameFleet) return;
  resetHistory();
  targets.clear();
  application.hidden = true;
  application.removeAttribute('href');
  // A manually selected fleet must supply its own contracts and export modes.
  for (const actor of Object.keys(methods)) delete methods[actor];
  inventory = {};
  imported.clear();
});
load('contracts', m => {
  if (m.schemas && m.endpoint) {
    if (!current) throw Error('Select a canister first.');
    const registry = imported.get(current) ?? new Map();
    const limits = (x: any) => ({ ...x.payload_limits, bytes: x.payload_limits.bytes + 11 });
    registry.set(m.endpoint, { id: m.id, schemas: m.schemas, request: limits(m.request), response: limits(m.response) });
    imported.set(current, registry);
  } else {
    for (const actor of Object.values<any>(m)) for (const endpoint of Object.values<any>(actor))
      if (!endpoint.request?.schema?.Root || !endpoint.reply?.schema?.Root) throw Error('Expected a Canic contracts.json inventory.');
    inventory = m;
  }
});
names();

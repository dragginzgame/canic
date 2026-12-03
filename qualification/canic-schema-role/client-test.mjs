// Run the exported service against the installed schema role over the test's raw transport.
import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import { createInterface } from 'node:readline';
import { pathToFileURL } from 'node:url';

const generated = pathToFileURL(process.env.CANIC_DB_ROLE_CLIENT + '/');
registerHooks({
  resolve(specifier, context, next) {
    if (context.parentURL?.startsWith(generated.href) && specifier.endsWith('.js'))
      return next(specifier.slice(0, -3) + '.ts', context);
    return next(specifier, context);
  },
});
const { clients, explorerReadPage } = await import(new URL('index.ts', generated));
const replies = createInterface({ input: process.stdin })[Symbol.asyncIterator]();
const catalog = clients.catalog('catalog', {
  async query(_, method, bytes) {
    const expected = legacyRequest.get(method);
    if (expected) assert.deepEqual(Array.from(bytes), expected);
    console.log(JSON.stringify([method, Array.from(bytes)]));
    const { done, value } = await replies.next();
    assert.ok(!done, 'missing installed reply');
    const reply = JSON.parse(value);
    if (expected) assert.deepEqual(reply, [...expected.slice(0, 10), 1, ...expected.slice(11)]);
    return Uint8Array.from(reply);
  },
});
// Pre-cut echo frames: IW, little-endian method ID, direction, Serde body, empty extension block.
const legacyRequest = new Map();
if (process.argv[2] === 'browse') {
  const request = { store: 'witness.catalog.v1', entity: 'Project', rows: 1, bytes: 128, after: null, key: null };
  const browse = async (change = {}) => (await catalog.canic_db_browse([ { ...request, ...change } ]))[0];
  const read = explorerReadPage(() => catalog);
  const signal = new AbortController().signal;
  const first = await read('catalog', request, signal);
  assert.deepEqual(first.columns, ['id']); // value and timestamps remain private
  assert.deepEqual(first.rows, [[{Scalar:'1'}]]);
  console.log('upgrade');
  assert.equal((await replies.next()).value, 'true');
  const second = await read('catalog', {...request, after:first.next}, signal);
  assert.equal(second.fingerprint, first.fingerprint);
  assert.deepEqual(second.rows, [[{Scalar:'2'}]]);
  if (second.next !== null) {
    const last = await read('catalog', {...request, after:second.next}, signal);
    assert.deepEqual(last.rows, []);
    assert.equal(last.next, null);
  }
  assert.deepEqual((await read('catalog', {...request, key:['2']}, signal)).rows, second.rows);
  const events = {...request, entity:'Event'};
  const page = await read('catalog', events, signal);
  const [kind, time] = page.rows[0];
  assert.deepEqual(kind, {Variant:['Opened', null]});
  assert.deepEqual(time, {Scalar:'-42'});
  const key = [kind.Variant[0], time.Scalar];
  assert.deepEqual((await read('catalog', {...events, key}, signal)).rows, page.rows);
  for (const invalid of [['Missing', '-42'], ['Opened', 'bad']])
    assert.equal((await browse({entity:'Event', key:{some:invalid}})).err.tag, 'InvalidPosition');
  const route = {store:'witness.routes.v1', entity:'Route'};
  assert.deepEqual((await browse(route)).ok.columns, ['id','value']);
  assert.deepEqual((await read('catalog', {...request, bytes:4}, signal)).rows, [['Truncated']]);
  for (const [change, reason] of [
    [{entity:'Route', key:{some:['2']}}, 'UnknownEntity'], [{store:'private'}, 'UnknownEntity'],
    [{key:{some:['2']}, after:{some:Uint8Array.from(first.next)}}, 'InvalidPosition'],
    [{rows:9}, 'Limit'], [{bytes:1025}, 'Limit'], [{...route, after:{some:Uint8Array.from(first.next)}}, 'InvalidCursor'],
  ]) assert.equal((await browse(change)).err.tag, reason);
} else {
  const id = Array.from({ length: 16 }, (_, i) => 255 - i);
  legacyRequest.set("echo_id", [0x49, 0x57, 0x7d, 0x03, 0xf8, 0x7d, 0x76, 0x70, 0x70, 0x47, 0, ...id, 0]);
  assert.deepEqual(await catalog.echo_id([id]), [id]);
  const [[[first], cursor]] = await catalog.project_page([null]);
  assert.equal(first, 1n);
  assert.ok(cursor.some instanceof Uint8Array);
  assert.ok(cursor.some.length < 128); // This two-row fixture has a one-byte Postcard length.
  legacyRequest.set("echo_cursor", [0x49, 0x57, 0xa2, 0x8d, 0x3c, 0xb2, 0xe8, 0x11, 0x37, 0xe8, 0, cursor.some.length, ...cursor.some, 0]);
  assert.deepEqual(await catalog.echo_cursor([cursor.some]), [cursor.some]);
  const [[rows, next]] = await catalog.project_page([cursor]);
  assert.deepEqual(rows, [2n]);
  if (next !== null)
    assert.deepEqual(await catalog.project_page([next]), [[[], null]]);
}
process.stdin.destroy();

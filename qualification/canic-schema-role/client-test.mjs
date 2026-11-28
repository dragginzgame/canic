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
const { clients } = await import(new URL('index.ts', generated));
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
process.stdin.destroy();

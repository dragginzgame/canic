import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { codec as update } from './canic_blob_update.ts';
import { codec as query } from './canic_blob_query.ts';
import { codec as management } from './canic_blob_management.ts';

const frames = JSON.parse(readFileSync(new URL('frames.json', import.meta.url)));
const maintenance = { tag: 'Maintenance', value: { __proto__: null, attempt: 1n, active: false } };
for (const [i, codec, request, reply] of [
  [0, update, { tag: 'Drain', value: 1n }, { ok: maintenance }],
  [1, query, { tag: 'Maintenance', value: null }, { ok: maintenance }],
  [2, management, null, { err: { tag: 'Denied', value: null } }],
]) {
  assert.deepEqual(Array.from(codec.encodeRequest([request])), frames[i][0]);
  assert.deepEqual(codec.decodeResponse(Uint8Array.from(frames[i][1])), [reply]);
}

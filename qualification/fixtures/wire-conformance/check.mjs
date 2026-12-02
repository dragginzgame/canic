import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { assertWireContract, loadClients } from './generated/conformance.mjs';

const clients = await loadClients();
const witness = (mode, input) => execFileSync(process.argv[2], [mode], { input: input ?? new Uint8Array() });
const request = { address: { city: 'Edinburgh', street: 'George Street' } };
const options = {
  mode: 'update', method: 'address_book',
  invoke: transport => clients.app('test', transport).address_book([request]),
  observeRequest: bytes => JSON.parse(witness('observe', bytes)),
  expectedRequest: request,
  replyBytes: witness('reply'),
  expectedReply: [{ address: { city: 'Bath', street: 'Queen Square' } }],
};

await assertWireContract(options);
await assert.rejects(
  assertWireContract({ ...options, observeRequest: bytes => JSON.parse(witness('observe-swapped', bytes)) }),
  { code: 'ERR_ASSERTION', message: /address_book request observed in Rust/ },
);
await assert.rejects(
  assertWireContract({ ...options, replyBytes: witness('reply-swapped') }),
  { code: 'ERR_ASSERTION', message: /address_book reply decoded by the client/ },
);

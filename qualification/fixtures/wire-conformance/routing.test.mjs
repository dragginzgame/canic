import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { routeSubnet } from './generated/routing.ts';

const members = [1, 2, 3, 4, 5].map(i => ({ subnet: [i, 2], hub: [i, 1] }));
const keys = [[], [1, 2, 3], [255], ...Array.from({ length: 256 }, (_, i) => [0, 0, 0, i])];

async function compareRoutes(roster) {
  const input = JSON.stringify({ members: roster.map(m => [m.subnet, m.hub]), keys });
  const expected = JSON.parse(execFileSync(process.argv[2], ['routes'], { input }));
  const actual = await Promise.all(keys.map(key => routeSubnet(roster, Uint8Array.from(key))));
  assert.deepEqual(actual, expected);
  return actual;
}

const original = await compareRoutes(members.slice(0, 4));
const expanded = await compareRoutes(members);
assert.deepEqual(expanded.slice(0, 3), [[1, 1], [2, 1], [3, 1]]);
assert.deepEqual(expanded[4], [4, 1]);
assert(expanded.some(hub => hub[0] === 5));
expanded.forEach((hub, i) => {
  if (hub[0] !== 5) assert.deepEqual(hub, original[i]);
});
assert.deepEqual(await compareRoutes(members.toReversed()), expanded);
const replaced = members.map(m => m.hub[0] === 4 ? { ...m, hub: [10, 1] } : m);
assert.deepEqual(await compareRoutes(replaced), expanded.map(hub => hub[0] === 4 ? [10, 1] : hub));
assert.deepEqual(await compareRoutes(members.toReversed().slice(1)), original);

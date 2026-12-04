// Both principals and wallet keys are raw bytes, never textual principal spellings.
type Bytes = Uint8Array | readonly number[];
type Destination<T> = { subnet: Bytes; hub: T };

function compare(a: Bytes, b: Bytes): number {
  for (let i = 0; i < Math.min(a.length, b.length); i++) {
    if (a[i] !== b[i]) return a[i] - b[i];
  }
  return a.length - b.length;
}

/** Highest random weight over subnet identities. Uses the cached roster only. */
export async function routeSubnet<T>(members: readonly Destination<T>[], key: Uint8Array): Promise<T | undefined> {
  const domain = new TextEncoder().encode('canic.subnet-hrw.v1\0');
  const prefix = new Uint8Array(domain.length + 8 + key.length);
  prefix.set(domain);
  new DataView(prefix.buffer).setBigUint64(domain.length, BigInt(key.length), false);
  prefix.set(key, domain.length + 8);
  let winner: { member: Destination<T>; score: Uint8Array } | undefined;
  for (const member of members) {
    const input = new Uint8Array(prefix.length + member.subnet.length);
    input.set(prefix);
    input.set(member.subnet, prefix.length);
    const score = new Uint8Array(await crypto.subtle.digest('SHA-256', input));
    const order = winner ? compare(score, winner.score) : 1;
    if (!winner || order > 0 || (order === 0 && compare(member.subnet, winner.member.subnet) < 0)) {
      winner = { member, score };
    }
  }
  return winner?.member.hub;
}

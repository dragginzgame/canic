// The host binds each generated client to its selected canister and signed transport.
import type { createService } from './BROWSE_SERVICE.js';

type Service = Pick<ReturnType<typeof createService>, 'canic_db_browse'>;
type Reply = Awaited<ReturnType<Service['canic_db_browse']>>[0];
type WireCell = Extract<Reply, { ok: unknown }>['ok']['rows'][number][number];
type Cell = 'Absent' | 'Truncated' | { Scalar: string } | { Sequence: Cell[] }
  | { Map: [Cell, Cell][] } | { Record: [string, Cell][] } | { Variant: [string, Cell | null] };

function cell(input: WireCell): Cell {
  switch (input.tag) {
    case 'Absent': case 'Truncated': return input.tag;
    case 'Scalar': return { Scalar: input.value };
    case 'Sequence': return { Sequence: input.value.map(cell) };
    case 'Map': return { Map: input.value.map(([k, v]) => [cell(k), cell(v)]) };
    case 'Record': return { Record: input.value.map(([k, v]) => [k, cell(v)]) };
    case 'Variant': {
      const [name, value] = input.value;
      return { Variant: [name, value === null ? null : cell(value.some)] };
    }
  }
}

interface Request {
  store: string; entity: string; after: number[] | null; key: string[] | null; rows: number; bytes: number;
}

/** Supply this function as ExplorerHost.readPage. The host owns login and cancellation. */
export function explorerReadPage(serviceFor: (canister: string, signal: AbortSignal) => Service) {
  return async (canister: string, request: Request, signal: AbortSignal) => {
    signal.throwIfAborted();
    const [reply] = await serviceFor(canister, signal).canic_db_browse([{
      ...request,
      after: request.after === null ? null : { some: Uint8Array.from(request.after) },
      key: request.key === null ? null : { some: request.key },
    }]);
    signal.throwIfAborted();
    if ('err' in reply) throw new Error('Database browse refused: ' + reply.err.tag);
    const { fingerprint, columns, rows, next } = reply.ok;
    return { fingerprint, columns: Array.from(columns), rows: rows.map(row => row.map(cell)), next: next === null ? null : Array.from(next.some) };
  };
}

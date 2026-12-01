import { Principal } from '@icp-sdk/core/principal';

// Wire manifest schema subset (see the generated Wire runtime).
export type Schema = { k: string; name?: string; item?: Schema; items?: Schema[]; max?: number; bits?: number; ok?: Schema; err?: Schema;
  extensions?: { name: string; id: number; required: boolean; value: Schema }[];
  fields?: { name: string; value: Schema }[]; variants?: { name: string; value: Schema }[] };
// Wire represents each optional extension as null or { some: value }.
export function recordFields(schema: Schema) {
  return [...(schema.fields ?? []), ...(schema.extensions ?? []).map(f => ({
    name: f.name, value: f.required ? f.value : { k: 'option', item: f.value }
  }))];
}

export function tupleItems(schema: Schema) {
  const items = [...(schema.items ?? [])];
  for (const f of schema.extensions ?? []) {
    items[f.id - 1] = f.required ? f.value : { k: 'option', item: f.value };
  }
  return items;
}
type Types = Record<string, Schema>;
type Node = { el: HTMLElement; read(): unknown };

// ULIDs: Crockford base32, 26 chars <-> 16 bytes.
const ALPHABET = '0123456789ABCDEFGHJKMNPQRSTVWXYZ';
export function ulidToBytes(text: string): number[] {
  if (text.length !== 26) throw Error(`ULID needs 26 characters: ${text}`);
  let n = 0n;
  for (const c of text.toUpperCase()) {
    const v = ALPHABET.indexOf(c);
    if (v < 0) throw Error(`bad ULID character "${c}"`);
    n = n * 32n + BigInt(v);
  }
  if (n >= 1n << 128n) throw Error("ULID exceeds 128 bits");
  return Array.from({ length: 16 }, (_, i) => Number((n >> BigInt(8 * (15 - i))) & 0xffn));
}
/** A fresh ULID: 48-bit millisecond time, then 80 random bits. */
export function newUlid(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  let ms = Date.now();
  for (let i = 5; i >= 0; i--, ms = Math.floor(ms / 256)) bytes[i] = ms % 256;
  return bytesToUlid(bytes);
}
export function bytesToUlid(bytes: ArrayLike<number>): string {
  let n = Array.from(bytes).reduce((acc, b) => (acc << 8n) | BigInt(b), 0n);
  let out = '';
  for (let i = 0; i < 26; i++, n >>= 5n) out = ALPHABET[Number(n & 31n)] + out;
  return out;
}
export const hex = (bytes: Uint8Array) => Array.from(bytes, b => b.toString(16).padStart(2, '0')).join('');
function fromHex(text: string) {
  if (!/^([0-9a-f]{2})*$/i.test(text)) throw Error('hex needs pairs of 0-9/a-f');
  return Uint8Array.from(text.match(/../g) ?? [], b => parseInt(b, 16));
}

// Tagged JSON, used by the raw editor and for list fields.
export function revive(_key: string, value: unknown): unknown {
  if (typeof value === 'string' && /^-?\d+n$/.test(value)) return BigInt(value.slice(0, -1));
  if (value && typeof value === 'object' && !Array.isArray(value)) {
    const v = value as Record<string, string>;
    if ('$principal' in v) return Principal.fromText(v.$principal).toUint8Array();
    if ('$hex' in v) return fromHex(v.$hex);
    if ('$ulid' in v) return ulidToBytes(v.$ulid);
    if ('$ulidBytes' in v) return Uint8Array.from(ulidToBytes(v.$ulidBytes));
  }
  return value;
}

const typeName = (ref: string) => ref.replace(/^Wire_/, '').replace(/_[0-9a-f]{16}$/, '');
const isUlid = (s: Schema) => s.k === 'ref' && s.name!.startsWith('Wire_Ulid_');
const isPrincipal = (s: Schema) => s.k === 'ref' && /^Wire_(NonAnonymous)?Principal_/.test(s.name!);
const resolve = (s: Schema, types: Types): Schema =>
  s.k === 'ref' && !isUlid(s) && !isPrincipal(s) ? resolve(types[s.name!], types) : s.k === 'newtype' ? resolve(s.item!, types) : s;

/** Compact Rust-like type for method signatures, e.g. "Option<Vec<principal>>". */
export function signatureType(s: Schema, types: Types, depth = 0): string {
  if (isUlid(s)) return 'Ulid';
  if (isPrincipal(s)) return 'principal';
  if (depth > 6) return '…';
  const next = (x: Schema) => signatureType(x, types, depth + 1);
  switch (s.k) {
    case 'ref': {
      const r = resolve(s, types);
      return r.k === 'record' || r.k === 'enum' ? typeName(s.name!) : next(r);
    }
    case 'newtype': return next(s.item!);
    case 'unit': return '()';
    case 'u': case 'i': return `${s.k}${s.bits}`;
    case 'float': return `f${s.bits}`;
    case 'option': return `Option<${next(s.item!)}>`;
    case 'list': case 'packed': return `Vec<${s.item ? next(s.item) : (s as { word?: string }).word}>`;
    case 'array': return `[${next(s.item!)}; ${s.max}]`;
    case 'extension-tuple': case 'tuple': return `(${tupleItems(s).map(next).join(', ')})`;
    case 'result': return `Result<${next(s.ok!)}, ${next(s.err!)}>`;
    case 'extension-record': return 'record';
    default: return s.k; // bool, text, bytes, record, enum
  }
}

const isByteArray = (s: Schema, types: Types) => {
  const r = resolve(s, types);
  return r.k === 'array' && resolve(r.item!, types).k === 'u' && resolve(r.item!, types).bits === 8;
};

/** Plain-language type, e.g. "optional list of principal". */
export function describe(s: Schema, types: Types, depth = 0): string {
  if (isUlid(s)) return 'ULID';
  if (isPrincipal(s)) return s.name!.includes('NonAnonymous') ? 'principal (not anonymous)' : 'principal';
  if (isByteArray(s, types)) return resolve(s, types).max === 16 ? 'ULID, or exactly 16 bytes as hex' : `exactly ${resolve(s, types).max} bytes as hex`;
  if (depth > 6) return '…';
  const next = (x: Schema) => describe(x, types, depth + 1);
  switch (s.k) {
    case 'ref': {
      const r = resolve(s, types);
      return r.k === 'record' || r.k === 'enum' ? typeName(s.name!) : next(r);
    }
    case 'newtype': return next(s.item!);
    case 'unit': return 'nothing';
    case 'bool': return 'yes/no';
    case 'u': case 'i': return `${s.k === 'u' ? 'whole number ≥ 0' : 'whole number'} (${s.bits}-bit)`;
    case 'float': return 'decimal number';
    case 'text': return s.max ? `text, max ${s.max} bytes` : 'text';
    case 'bytes': return s.max ? `bytes as hex, max ${s.max}` : 'bytes as hex';
    case 'option': return `optional ${next(s.item!)}`;
    case 'list': case 'packed': return `list of ${s.item ? next(s.item) : (s as { word?: string }).word}`;
    case 'array': return `${s.max} × ${next(s.item!)}`;
    case 'extension-tuple': case 'tuple': return `(${tupleItems(s).map(next).join(', ')})`;
    case 'result': return `Result<${next(s.ok!)}, ${next(s.err!)}>`;
    case 'extension-record': case 'record': return 'record';
    case 'enum': return `one of ${s.variants!.map(v => v.name).join(' | ')}`;
    default: return s.k;
  }
}

function h<K extends keyof HTMLElementTagNameMap>(tag: K, props: Record<string, unknown> = {}, ...children: (Node | HTMLElement | string)[]): HTMLElementTagNameMap[K] {
  const el: HTMLElementTagNameMap[K] = Object.assign(document.createElement(tag), props);
  el.append(...children.map(c => (typeof c === 'string' || c instanceof HTMLElement ? c : c.el)));
  return el;
}

// One text box whose content converts to a Wire value; empty means "absent" for optional fields.
function scalar(schema: Schema, types: Types, path: string, optional: boolean): Node | undefined {
  const s = resolve(schema, types);
  const parse = ((): ((v: string) => unknown) | undefined => {
    if (isUlid(s)) return v => ulidToBytes(v.trim());
    if (isPrincipal(s)) return v => Principal.fromText(v.trim()).toUint8Array();
    if (isByteArray(s, types)) return v => {
      // A 16-byte array is usually a ULID: accept its 26-character text too.
      if (s.max === 16 && v.trim().length === 26) return ulidToBytes(v.trim());
      const bytes = Array.from(fromHex(v.trim()));
      if (bytes.length !== s.max) throw Error(`needs exactly ${s.max} bytes (${s.max! * 2} hex characters)`);
      return bytes;
    };
    switch (s.k) {
      case 'text': return v => v;
      case 'bytes': return v => fromHex(v.trim());
      case 'float': return v => { const n = Number(v); if (!Number.isFinite(n)) throw Error('not a number'); return n; };
      case 'u': case 'i': return v => {
        if (!/^-?\d+$/.test(v.trim())) throw Error('not a whole number');
        return s.bits! > 32 ? BigInt(v.trim()) : Number(v.trim());
      };
      default: return undefined;
    }
  })();
  if (!parse) return undefined;
  // A required ULID is usually a new ID or an idempotency key: start with a fresh one and keep it for retries.
  const fresh = !optional && (isUlid(s) || (isByteArray(s, types) && s.max === 16 && /(request_id|idempotency_key)$/.test(path)));
  const input = h('input', { placeholder: optional ? 'leave empty for none' : '', value: fresh ? newUlid() : '' });
  return {
    el: input,
    read() {
      if (optional && input.value === '') return null;
      try {
        const value = parse(input.value);
        return optional ? { some: value } : value;
      } catch (error) {
        throw Error(`${path}: ${(error as Error).message}`);
      }
    },
  };
}

export function build(s: Schema, types: Types, path = 'request', depth = 0): Node {
  if (depth > 12) throw Error(`${path}: type nests too deeply for the form; use raw JSON`);
  const direct = scalar(s, types, path, false);
  if (direct) return direct;
  const r = resolve(s, types);
  const nested = (x: Schema, p: string) => build(x, types, p, depth + 1);
  switch (r.k) {
    case 'unit': return { el: h('em', {}, 'No input needed.'), read: () => null };
    case 'bool': {
      const box = h('input', { type: 'checkbox' });
      return { el: h('label', { className: 'check' }, box, ' yes'), read: () => box.checked };
    }
    case 'option': {
      const inline = scalar(r.item!, types, path, true);
      if (inline) return inline;
      const box = h('input', { type: 'checkbox' });
      const inner = nested(r.item!, path);
      const body = h('div', { hidden: true }, inner.el);
      box.onchange = () => { body.hidden = !box.checked; };
      return {
        el: h('div', {}, h('label', { className: 'check' }, box, ' include'), body),
        read: () => (box.checked ? { some: inner.read() } : null),
      };
    }
    case 'extension-record': case 'record': {
      const fields = recordFields(r).map(f => ({ f, node: nested(f.value, `${path}.${f.name}`) }));
      return {
        el: h('div', { className: 'record' }, ...fields.map(({ f, node }) => field(f.name, f.value, types, node))),
        read: () => Object.fromEntries(fields.map(({ f, node }) => [f.name, node.read()])),
      };
    }
    case 'extension-tuple': case 'tuple': {
      const schemas = tupleItems(r);
      const items = schemas.map((x, i) => nested(x, `${path}[${i}]`));
      return {
        el: h('div', { className: 'record' }, ...items.map((node, i) => field(`#${i + 1}`, schemas[i], types, node))),
        read: () => items.map(node => node.read()),
      };
    }
    case 'enum': {
      const select = h('select', {}, ...r.variants!.map(v => new Option(v.name, v.name)));
      const holder = h('div');
      let current: Node;
      const show = () => {
        const v = r.variants!.find(x => x.name === select.value)!;
        current = resolve(v.value, types).k === 'unit'
          ? { el: h('span'), read: () => null }
          : nested(v.value, `${path}.${v.name}`);
        holder.replaceChildren(current.el);
      };
      select.onchange = show;
      show();
      return { el: h('div', {}, select, holder), read: () => ({ tag: select.value, value: current.read() }) };
    }
    default: {
      // Lists and fixed arrays: tagged JSON keeps this small.
      const area = h('textarea', { rows: 2, value: '[]' });
      return {
        el: h('div', {}, area, h('small', {}, ' JSON list; tags like {"$principal":"…"} work here')),
        read() {
          try {
            return JSON.parse(area.value, revive);
          } catch (error) {
            throw Error(`${path}: ${(error as Error).message}`);
          }
        },
      };
    }
  }
}

function field(name: string, s: Schema, types: Types, node: Node) {
  const optional = resolve(s, types).k === 'option';
  return h('div', { className: 'field' },
    h('div', { className: 'field-label' },
      h('strong', {}, name), ' ',
      h('span', { className: optional ? 'tag optional' : 'tag required' }, optional ? 'optional' : 'required'), ' ',
      h('small', {}, describe(s, types).replace(/^optional /, ''))),
    node.el);
}

/** The whole request form, with a heading describing the root type. */
export function requestForm(root: Schema, types: Types): Node {
  const node = build(root, types);
  const resolved = resolve(root, types);
  const wrap = resolved.k === 'record' || resolved.k === 'unit'
    ? node.el
    : field('value', root, types, node);
  return { el: h('div', {}, wrap), read: node.read };
}

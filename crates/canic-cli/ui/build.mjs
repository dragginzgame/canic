// Bundle exactly the Wire runtime that this checkout resolves for canic-host.
import { execFileSync } from 'node:child_process';
import { readFileSync, appendFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { build } from 'esbuild';

const metadata = JSON.parse(execFileSync('cargo', ['metadata', '--locked', '--offline', '--format-version', '1'], {maxBuffer: 64 << 20}));
const host = metadata.packages.find(p => p.name === 'canic-host');
const wire = metadata.resolve.nodes.find(n => n.id === host.id).deps.find(d => d.name === 'ic_wire');
const supplier = metadata.packages.find(p => p.id === wire.pkg);
const result = await build({
  metafile: true,
  entryPoints: ['console.ts'], outfile: 'console.js', bundle: true, format: 'esm',
  target: 'es2022', minify: true, legalComments: 'eof',
  alias: { 'wire-runtime': resolve(dirname(supplier.manifest_path), 'src/typescript/runtime.ts') }
});

// Distribute the runtime dependencies' license texts in the standalone bundle.
const licenses = new Map();
function notice(name, file) {
  const contents = readFileSync(file, 'utf8').trim();
  licenses.set(contents, [...(licenses.get(contents) ?? []), name]);
}
const packages = new Set(Object.keys(result.metafile.inputs).flatMap(input => {
  const match = input.match(/node_modules\/((?:@[^/]+\/)?[^/]+)/);
  return match ? [match[1]] : [];
}));
for (const name of [...packages].sort()) {
  const root = resolve('node_modules', name);
  const file = name === '@icp-sdk/core' ? resolve('node_modules/@dfinity/cbor/LICENSE')
    : resolve(root, name === 'tslib' ? 'LICENSE.txt' : 'LICENSE');
  notice(name, file);
  if (name === 'tslib') notice(name, resolve(root, 'CopyrightNotice.txt'));
}
notice(supplier.name, resolve(dirname(supplier.manifest_path), 'LICENSE.md'));
for (const [contents, names] of licenses) {
  appendFileSync('console.js', '\n/*! ' + names.join(', ') + '\n' + contents.replaceAll('*/', '* /') + '\n*/\n');
}

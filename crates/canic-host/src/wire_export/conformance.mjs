// Node CI entry point shipped beside the exported TypeScript sources.
import { Assert } from 'node:assert';
import { registerHooks } from 'node:module';

// Wire decodes records into null-prototype objects. Compare their named values.
const assert = new Assert({ skipPrototype: true });

export async function loadClients() {
  const directory = new URL('.', import.meta.url).href;
  const hooks = registerHooks({
    resolve(specifier, context, next) {
      if (context.parentURL?.startsWith(directory) && specifier.startsWith('./') && specifier.endsWith('.js')) {
        return { ...next(specifier.slice(0, -3) + '.ts', context), format: 'module-typescript' };
      }
      if (context.parentURL === import.meta.url && specifier === './index.ts') {
        return { ...next(specifier, context), format: 'module-typescript' };
      }
      return next(specifier, context);
    },
  });
  try {
    return (await import('./index.ts')).clients;
  } finally {
    hooks.deregister();
  }
}

// observeRequest decodes the actual outgoing bytes in Rust. replyBytes comes from
// a separately constructed Rust value. Neither direction uses the other's result.
export async function assertWireContract({ mode, method, invoke, observeRequest, expectedRequest, replyBytes, expectedReply }) {
  let calls = 0;
  const transport = {
    async [mode](_id, name, bytes) {
      assert.equal(name, method, 'generated method name');
      assert.equal(++calls, 1, 'expected a single generated call');
      assert.deepStrictEqual(await observeRequest(bytes), expectedRequest, method + ' request observed in Rust');
      return replyBytes;
    },
  };
  const reply = await invoke(transport);
  assert.equal(calls, 1, 'generated method did not call the transport');
  assert.deepStrictEqual(reply, expectedReply, method + ' reply decoded by the client');
}

// Canic issuer frames and Auth Message<T> both carry one positional body.
export function bodyCodec<Q, R>(frame: {
  encodeRequest(value: readonly [Q]): Uint8Array;
  decodeRequest(bytes: Uint8Array): readonly [Q];
  encodeResponse(value: readonly [R]): Uint8Array;
  decodeResponse(bytes: Uint8Array): readonly [R];
}) {
  return {
    encodeRequest: (body: Q) => frame.encodeRequest([body]),
    decodeRequest: (bytes: Uint8Array) => frame.decodeRequest(bytes)[0],
    encodeResponse: (body: R) => frame.encodeResponse([body]),
    decodeResponse: (bytes: Uint8Array) => frame.decodeResponse(bytes)[0],
  };
}

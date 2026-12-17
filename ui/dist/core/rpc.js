let nextRpcId = 1;

/**
 * Invokes a JSON-RPC 2.0 method on the KafuuCheck Studio server (`POST /rpc`).
 */
export async function rpcCall(method, params = {}) {
  const id = nextRpcId++;
  const resp = await fetch('/rpc', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ jsonrpc: '2.0', id, method, params }),
  });
  const data = await resp.json();
  if (data.error) {
    throw new Error(`${data.error.message} (code ${data.error.code})`);
  }
  return data.result;
}

// WebKit has no setting that resolves a name to this computer: it asks a proxy of the tests', which
// connects the made-up provider's name to the loopback address and refuses whatever is not on this
// computer.

import { createServer, request } from 'node:http';
import { connect, type AddressInfo } from 'node:net';

const local = new Set(['127.0.0.1', 'id.orbis.example']);

export async function proxy(): Promise<{ address: string; stop: () => void }> {
  const server = createServer((asked, answer) => {
    const url = new URL(asked.url ?? '/', 'http://unknown.invalid');
    if (!local.has(url.hostname)) return void answer.writeHead(403).end();
    const forwarded = request({ host: '127.0.0.1', port: url.port, path: url.pathname + url.search, method: asked.method, headers: asked.headers }, (said) => {
      answer.writeHead(said.statusCode ?? 502, said.rawHeaders);
      said.pipe(answer);
    });
    forwarded.on('error', () => answer.destroy());
    answer.on('close', () => forwarded.destroy());
    asked.pipe(forwarded);
  });
  server.on('connect', (asked, browser, head) => {
    const [host, port] = (asked.url ?? '').split(':');
    browser.on('error', () => {});
    if (!local.has(host)) return void browser.end('HTTP/1.1 403 Forbidden\r\n\r\n');
    const there = connect(Number(port), '127.0.0.1', () => {
      browser.write('HTTP/1.1 200 Connection Established\r\n\r\n');
      there.write(head);
      there.pipe(browser).pipe(there);
    });
    there.on('error', () => browser.destroy());
    browser.on('close', () => there.destroy());
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address() as AddressInfo;
  return { address: `http://127.0.0.1:${port}`, stop: () => void server.close().closeAllConnections() };
}

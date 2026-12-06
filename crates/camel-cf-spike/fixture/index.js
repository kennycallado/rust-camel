// Local test double for the upstream service binding. Not part of the product.
const stats = { requests: 0, aborted: 0, slowStarted: 0, lastPath: null, lastHeaders: {} };

export default {
  async fetch(request) {
    const url = new URL(request.url);
    if (url.pathname === '/__stats') return Response.json(stats);
    if (url.pathname === '/__reset') { for (const k of Object.keys(stats)) stats[k] = typeof stats[k] === 'number' ? 0 : null; stats.lastHeaders = {}; return new Response('reset'); }
    stats.requests++;
    stats.lastPath = url.pathname;
    stats.lastHeaders = Object.fromEntries(request.headers);
    const body = await request.text();
    if (url.pathname === '/slow') {
      stats.slowStarted++;
      await new Promise((resolve) => {
        const t = setTimeout(resolve, 5000);
        request.signal.addEventListener('abort', () => { stats.aborted++; clearTimeout(t); resolve(); });
      });
      return new Response('{"slow":true}', { headers: { 'content-type': 'application/json' } });
    }
    let parsed = {};
    try { parsed = JSON.parse(body); } catch {}
    if (parsed.sku === 'boom') return new Response('SECRET upstream stack trace', { status: 500 });
    if (parsed.sku === 'conflict') return new Response('{"detail":"SECRET duplicate"}', { status: 409 });
    if (parsed.sku === 'redirect') return new Response(null, { status: 302, headers: { location: 'https://example.invalid/' } });
    if (parsed.sku === 'huge') return new Response('x'.repeat(300 * 1024));
    return Response.json({ path: url.pathname, echo: parsed });
  },
};

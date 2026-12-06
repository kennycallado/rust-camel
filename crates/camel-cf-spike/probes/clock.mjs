// Clock diagnostics in workerd (see src/../camel-api clock module docs).
const MAIN = 'http://127.0.0.1:8787';
const out = [];
const ok = (n, c, d) => { out.push(c); console.log(`${c ? 'PASS' : 'FAIL'}  ${n}${c ? '' : '  -> ' + d}`); };

let t, dt, r, body;

// 4e9 ms exceeds setTimeout's signed 32-bit limit: an unchunked timer fires
// immediately and the route answers "fired-early". Chunked, it stays pending
// until the client gives up.
const ac = new AbortController(); setTimeout(() => ac.abort(), 600);
t = performance.now();
const outcome = await fetch(MAIN + '/delay-huge', { signal: ac.signal }).then(async (x) => `answered:${x.status}:${await x.text()}`, (e) => e.name);
dt = performance.now() - t;
ok('huge delay waits instead of firing early', outcome === 'AbortError' && dt >= 550, `${outcome} ${dt.toFixed(0)}ms`);

// The abandoned timer must not poison the isolate.
r = await fetch(MAIN + '/health');
ok('isolate still serves after abandoning a huge sleep', r.status === 200 && (await r.text()) === 'ok', r.status);
r = await fetch(MAIN + '/delay'); body = await r.text();
ok('a normal delay still completes afterwards', r.status === 200 && body === 'delayed', `${r.status} ${body}`);

const bad = out.filter((x) => !x).length; console.log(`${out.length - bad}/${out.length} passed`); process.exit(bad ? 1 : 0);

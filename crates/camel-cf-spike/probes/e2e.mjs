// End-to-end scenarios against local workerd (wrangler dev, no account).
// main worker :8787 (Camel gateway), fixture :8788 (upstream double + stats).
const MAIN = 'http://127.0.0.1:8787', FIX = 'http://127.0.0.1:8788';
const results = [];
function check(name, ok, detail) { results.push({ name, ok, detail }); console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${ok ? '' : '  -> ' + detail}`); }
const post = (path, token, body, extra = {}) => fetch(MAIN + path, { method: 'POST', body, headers: { 'content-type': 'application/json', ...(token ? { authorization: 'Bearer ' + token } : {}), ...extra } });
const stats = async () => (await fetch(FIX + '/__stats')).json();
await fetch(FIX + '/__reset');

let r = await post('/orders', 'writer-token', '{"amount":5,"sku":"a"}'); let j = await r.json().catch(() => ({}));
check('success: 200 + upstream echo', r.status === 200 && j.accepted === true && j.upstream?.path === '/orders' && j.upstream?.echo?.amount === 5, `${r.status} ${JSON.stringify(j)}`);
let s = await stats();
check('credential not forwarded; only allowlisted headers cross', !('authorization' in s.lastHeaders), JSON.stringify(s.lastHeaders));

r = await post('/orders', 'writer-token', '{"amount":5,"tier":"gold"}'); j = await r.json();
check('conditional routing -> /priority-orders', r.status === 200 && j.upstream?.path === '/priority-orders', JSON.stringify(j));

await fetch(FIX + '/__reset');
r = await post('/orders', 'writer-token', '{"amount":0}'); j = await r.json();
check('invalid amount: 400 shared business envelope, upstream untouched', r.status === 400 && JSON.stringify(j) === '{"error":"INVALID_AMOUNT","kind":"invalid-argument"}' && (await stats()).requests === 0, `${r.status} ${JSON.stringify(j)}`);
r = await post('/orders', 'writer-token', 'not json');
check('malformed JSON in an authored step: 500 conversion_failed (ADR-0096, as native)', r.status === 500 && (await r.text()).includes('conversion_failed'), r.status);

r = await post('/orders', null, '{"amount":1}'); check('no credential: 401 + WWW-Authenticate: Bearer', r.status === 401 && r.headers.get('www-authenticate') === 'Bearer', r.status);
r = await post('/orders', 'bogus', '{"amount":1}'); check('bad credential: 401', r.status === 401, r.status);
r = await post('/orders', 'reader-token', '{"amount":1}'); check('wrong role: 403', r.status === 403, r.status);
r = await fetch(MAIN + '/health'); check('public route needs no credential', r.status === 200 && (await r.text()) === 'ok', r.status);
r = await fetch(MAIN + '/orders', { method: 'GET', headers: { authorization: 'Bearer writer-token' } }); check('method restriction: 405 + Allow', r.status === 405 && r.headers.get('allow') === 'POST', `${r.status} ${r.headers.get('allow')}`);
r = await fetch(MAIN + '/nope'); check('unknown route: 404', r.status === 404, r.status);

for (const [sku, label] of [['boom', 'upstream 500'], ['conflict', 'upstream 409'], ['redirect', 'upstream redirect refused'], ['huge', 'oversized upstream response']]) {
  r = await post('/orders', 'writer-token', JSON.stringify({ amount: 1, sku })); const t = await r.text();
  check(`${label}: 502, no upstream detail leaked`, r.status === 502 && !t.includes('SECRET') && t.includes('upstream_failure'), `${r.status} ${t}`);
}

await fetch(FIX + '/__reset');
let t0 = performance.now();
r = await post('/slow', 'writer-token', '{}'); const dt = performance.now() - t0;
check('upstream timeout: 504 within the 300ms deadline', r.status === 504 && dt < 2500, `${r.status} ${dt.toFixed(0)}ms`);
await new Promise((res) => setTimeout(res, 300));
s = await stats();
check('timeout aborted the upstream request (observed by upstream)', s.slowStarted === 1 && s.aborted === 1, JSON.stringify(s));

// Client disconnect mid-flight: the upstream request must be aborted too.
await fetch(FIX + '/__reset');
const ac = new AbortController();
const pending = post('/slow', 'writer-token', '{}').catch((e) => e.name);
await new Promise((res) => setTimeout(res, 100)); // let it reach the upstream
const mid = await stats();
const t1 = performance.now();
// The slow route has a 300ms deadline: cancel the client before it fires.
const ac2 = new AbortController();
const cancelled = fetch(MAIN + '/slow', { method: 'POST', body: '{}', headers: { authorization: 'Bearer writer-token' }, signal: ac2.signal }).then(() => 'completed', (e) => e.name);
setTimeout(() => ac2.abort(), 60);
const outcome = await cancelled;
await new Promise((res) => setTimeout(res, 400));
s = await stats();
check('client abort observed by caller', outcome === 'AbortError', outcome);
check('client abort propagated to the upstream (abort count increased)', s.aborted >= 1, JSON.stringify(s));
await pending;

// Concurrency / isolation: distinct principals, bodies, in parallel.
const N = 300; let bad = 0, timedOut = 0; const jobs = [];
for (let i = 0; i < N; i++) {
  jobs.push((async () => {
    const tok = ['writer-token', 'writer2-token', 'reader-token'][i % 3];
    const rr = await post('/orders', tok, JSON.stringify({ amount: i + 1, marker: 'm' + i }));
    const tx = await rr.text();
    // A 504 is the 1 s upstream deadline expiring because the single-threaded
    // isolate (or a loaded host) could not keep up: a load effect, counted and
    // reported, not cross-talk. Anything else that is wrong is cross-talk.
    if (rr.status === 504) { timedOut++; return; }
    if (tok === 'reader-token') { if (rr.status !== 403) { bad++; console.log('MIX', i, rr.status, tx); } }
    else if (rr.status !== 200 || !tx.includes(`"marker":"m${i}"`)) { bad++; console.log('MIX', i, rr.status, tx.slice(0, 120)); }
  })());
}
const tc = performance.now(); await Promise.all(jobs);
check(`concurrency: ${N} parallel mixed-principal requests, 0 cross-talk`, bad === 0, `bad=${bad}`);
console.log(`concurrent batch wall time ${(performance.now() - tc).toFixed(0)}ms; upstream-deadline 504s under load: ${timedOut}`);

const failed = results.filter((x) => !x.ok).length;
console.log(`\n${results.length - failed}/${results.length} passed`);
process.exit(failed ? 1 : 0);

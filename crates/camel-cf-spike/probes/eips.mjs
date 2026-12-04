// The four formerly-panicking EIPs, executing in workerd.
const MAIN = 'http://127.0.0.1:8787', THR = 'http://127.0.0.1:8789';
const out = [];
const ok = (n, c, d) => { out.push(c); console.log(`${c ? 'PASS' : 'FAIL'}  ${n}${c ? '' : '  -> ' + d}`); };
let t = performance.now(); let r = await fetch(MAIN + '/delay'); let dt = performance.now() - t;
ok('delay: 150ms sleep completes', r.status === 200 && (await r.text()) === 'delayed' && dt >= 140, `${r.status} ${dt.toFixed(0)}ms`);
r = await fetch(MAIN + '/parallel-split', { method: 'POST', body: 'a\nb\nc\nd' }); let tx = await r.text();
ok('parallel split: ordered aggregate', r.status === 200 && tx === '["item:a","item:b","item:c","item:d"]', `${r.status} ${tx}`);
r = await fetch(MAIN + '/fan-out', { method: 'POST', body: 'x' }); tx = await r.text();
ok('parallel multicast: aggregate returned', r.status === 200, `${r.status} ${tx}`);
// throttle: 2 per second, 5 calls -> the 3rd..5th are delayed
t = performance.now(); const times = [];
for (let i = 0; i < 5; i++) { const s = performance.now(); const rr = await fetch(THR + '/throttle'); times.push(Math.round(performance.now() - s)); if (rr.status !== 200) { ok('throttle status', false, rr.status); } }
dt = performance.now() - t;
ok(`throttle (delay strategy, 2/s): 5 calls take >= ~1s (took ${dt.toFixed(0)}ms; per-call ${times})`, dt >= 900, `${dt}`);
const bad = out.filter((x) => !x).length; console.log(`${out.length - bad}/${out.length} passed`); process.exit(bad ? 1 : 0);

// Latency, per-request CPU (from workerd's /proc counters) and memory. Local workerd only.
import { readFileSync, readdirSync } from 'node:fs';
const MAIN = 'http://127.0.0.1:8787', FIX = 'http://127.0.0.1:8788';
const pids = readdirSync('/proc').filter((p) => /^\d+$/.test(p)).filter((p) => { try { return readFileSync(`/proc/${p}/cmdline`, 'utf8').includes('workerd'); } catch { return false; } });
const ticks = () => pids.reduce((a, p) => { try { const f = readFileSync(`/proc/${p}/stat`, 'utf8').split(') ')[1].split(' '); return a + Number(f[11]) + Number(f[12]); } catch { return a; } }, 0);
const rss = () => pids.reduce((a, p) => { try { return a + Number(/VmRSS:\s+(\d+)/.exec(readFileSync(`/proc/${p}/status`, 'utf8'))[1]); } catch { return a; } }, 0);
const HZ = 100; // clock ticks per second
async function bench(name, url, opts, n) {
  for (let i = 0; i < 50; i++) await (await fetch(url, opts)).arrayBuffer();
  const lat = []; const t0 = ticks();
  for (let i = 0; i < n; i++) { const s = performance.now(); await (await fetch(url, opts)).arrayBuffer(); lat.push(performance.now() - s); }
  const cpuMs = ((ticks() - t0) * 1000) / HZ;
  lat.sort((a, b) => a - b); const q = (p) => lat[Math.floor(p * n)].toFixed(2);
  console.log(`${name.padEnd(28)} n=${n} p50=${q(.5)}ms p90=${q(.9)}ms p99=${q(.99)}ms  workerd CPU/request=${(cpuMs / n).toFixed(3)}ms`);
}
console.log('workerd pids', pids.join(','), 'RSS(MB) before load', (rss() / 1024).toFixed(0));
await bench('fixture echo (baseline)', FIX + '/orders', { method: 'POST', body: '{"a":1}' }, 1000);
await bench('gateway GET /health (public)', MAIN + '/health', {}, 1000);
const auth = { method: 'POST', body: '{"amount":5}', headers: { authorization: 'Bearer writer-token', 'content-type': 'application/json' } };
await bench('gateway POST /orders (full)', MAIN + '/orders', auth, 1000);
console.log('RSS(MB) after load', (rss() / 1024).toFixed(0));

// Cold path: spawn a fresh `wrangler dev` for the gateway and time the first requests after "Ready".
import { spawn } from 'node:child_process';
const W = process.env.WRANGLER; const N = Number(process.env.N || 5);
for (let i = 0; i < N; i++) {
  const port = 8800 + i;
  const child = spawn(W, ['dev', '--local', '-c', 'wrangler.run.toml', '--port', String(port), '--ip', '127.0.0.1', '--inspector-port', String(9300 + i)], { stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env, WRANGLER_SEND_METRICS: 'false', CI: '1' } });
  await new Promise((res) => { const on = (d) => { if (String(d).includes('Ready on')) res(); }; child.stdout.on('data', on); child.stderr.on('data', on); });
  const t0 = performance.now(); let r = await fetch(`http://127.0.0.1:${port}/health`); await r.text(); const first = performance.now() - t0;
  const t1 = performance.now(); r = await fetch(`http://127.0.0.1:${port}/health`); await r.text(); const second = performance.now() - t1;
  const t2 = performance.now(); r = await fetch(`http://127.0.0.1:${port}/orders`, { method: 'POST', body: '{"amount":5}', headers: { authorization: 'Bearer writer-token' } }); await r.text(); const orders = performance.now() - t2;
  console.log(`run ${i}: first /health (instantiate + parse + compile + run) ${first.toFixed(0)}ms, second ${second.toFixed(0)}ms, first /orders ${orders.toFixed(0)}ms (status ${r.status})`);
  child.kill('SIGTERM'); await new Promise((res) => setTimeout(res, 1500));
}

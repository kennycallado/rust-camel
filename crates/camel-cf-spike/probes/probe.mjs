const base = 'http://127.0.0.1:8787/';
async function call(path, body='', headers={}) {
  const t=performance.now();
  try {
    const r = await fetch(base+path,{method:'POST',body,headers});
    const txt = await r.text();
    console.log(`${path.padEnd(10)} ${JSON.stringify(headers)} body=${JSON.stringify(body).slice(0,30)} -> ${r.status} ${JSON.stringify(txt).slice(0,150)} x-seen-by=${r.headers.get('x-seen-by')} (${(performance.now()-t).toFixed(1)}ms)`);
  } catch(e) { console.log(path,'FETCH ERR',e.message); }
}
await call('classify','hello world');
await call('classify','x',{kind:'vip'});
await call('classify','nothing');
await call('filtered','x',{allow:'yes'});
await call('filtered','x',{allow:'no'});
await call('split','a\nb\nc');
await call('parse','{"a":1}');
await call('parse','not json');
await call('missing','');
await call('delay','');
await call('classify','hello again');

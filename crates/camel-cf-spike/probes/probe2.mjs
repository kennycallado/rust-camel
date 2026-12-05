const base='http://127.0.0.1:8787/';
async function call(path, body='', headers={}) {
  const ac=new AbortController(); const to=setTimeout(()=>ac.abort(),6000);
  const t=performance.now();
  try { const r=await fetch(base+path,{method:'POST',body,headers,signal:ac.signal}); const txt=await r.text();
    console.log(`${path.padEnd(14)} -> ${r.status} ${JSON.stringify(txt).slice(0,130)} (${(performance.now()-t).toFixed(0)}ms)`);
  } catch(e){ console.log(path.padEnd(14),'ERR',e.name,(performance.now()-t).toFixed(0)+'ms'); } finally{clearTimeout(to);}
}
for (const p of ['classify','throttle','multicast-seq','multicast-par','split','split-par','delay','classify']) await call(p,'hello');

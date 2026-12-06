const base='http://127.0.0.1:8787/';
// isolation: 400 concurrent mixed requests, each checks its own echo / own header routing
let bad=0, n=400;
const jobs=[];
for(let i=0;i<n;i++){
  jobs.push((async()=>{
    if(i%2===0){ const body='echo-'+i+'-'+Math.random();
      const r=await fetch(base+'filtered',{method:'POST',body,headers:{allow:'no'}}); const t=await r.text();
      if(t!==body){bad++; console.log('MISMATCH',i,t,body);}
    } else { const vip=i%4===1;
      const r=await fetch(base+'classify',{method:'POST',body:'zzz',headers:vip?{kind:'vip'}:{}}); const t=await r.text();
      const exp=vip?'vip-path':'default-path'; if(t!==exp){bad++; console.log('MISMATCH',i,t,exp);} }
  })());
}
const t0=performance.now(); await Promise.all(jobs); const dt=performance.now()-t0;
console.log(`concurrent n=${n} mismatches=${bad} total=${dt.toFixed(0)}ms`);
// sequential latency
const lat=[]; for(let i=0;i<300;i++){const t=performance.now(); const r=await fetch(base+'classify',{method:'POST',body:'hello'}); await r.text(); lat.push(performance.now()-t);}
lat.sort((a,b)=>a-b); const q=p=>lat[Math.floor(p*lat.length)].toFixed(2);
console.log(`sequential classify n=300 p50=${q(.5)}ms p90=${q(.9)}ms p99=${q(.99)}ms`);
// baseline: 404 route (handler+yaml cache lookup only miss path re-parses yaml)
const lat2=[]; for(let i=0;i<300;i++){const t=performance.now(); const r=await fetch(base+'filtered',{method:'POST',body:'x',headers:{allow:'no'}}); await r.text(); lat2.push(performance.now()-t);}
lat2.sort((a,b)=>a-b); const q2=p=>lat2[Math.floor(p*lat2.length)].toFixed(2);
console.log(`sequential filtered n=300 p50=${q2(.5)}ms p90=${q2(.9)}ms p99=${q2(.99)}ms`);

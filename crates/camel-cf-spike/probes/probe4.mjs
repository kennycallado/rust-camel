const base='http://127.0.0.1:8787/';
async function lat(path,opts,n=400){const a=[];for(let i=0;i<n;i++){const t=performance.now();const r=await fetch(base+path,opts);await r.text();a.push(performance.now()-t);}a.sort((x,y)=>x-y);return `p50=${a[n>>1].toFixed(2)} p90=${a[Math.floor(n*.9)].toFixed(2)} p99=${a[Math.floor(n*.99)].toFixed(2)}`;}
let t=performance.now(); await (await fetch(base+'__ping')).text(); console.log('first ping (cold)',(performance.now()-t).toFixed(1),'ms');
t=performance.now(); await (await fetch(base+'classify',{method:'POST',body:'hello'})).text(); console.log('first classify (parse+compile+run)',(performance.now()-t).toFixed(1),'ms');
console.log('ping    ',await lat('__ping',{}));
console.log('classify',await lat('classify',{method:'POST',body:'hello'}));
console.log('filtered',await lat('filtered',{method:'POST',body:'x',headers:{allow:'yes'}}));

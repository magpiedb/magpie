import {createRequire} from "module";
const pw=createRequire("/opt/node22/lib/node_modules/x.js")("playwright");
export const base=process.env.BASE;
export const tid=n=>(0xaaa00000+n).toString(16).padStart(32,'0');
export async function open(opt={}){
 const b=await pw.chromium.launch();const ctx=await b.newContext({viewport:{width:1440,height:900}});const page=await ctx.newPage();
 const c=await ctx.newCDPSession(page);await c.send('Performance.enable');await c.send('Network.enable');
 const reqs=new Map();let polls=[];
 c.on('Network.requestWillBeSent',e=>reqs.set(e.requestId,{url:e.request.url.replace(base,''),m:e.request.method,body:e.request.postData,t:e.timestamp}));
 c.on('Network.loadingFinished',e=>{const r=reqs.get(e.requestId);if(r){r.bytes=e.encodedDataLength;r.end=e.timestamp}});
 c.on('Network.loadingFailed',e=>{const r=reqs.get(e.requestId);if(r){r.failed=e.errorText;r.end=e.timestamp}});
 await page.addInitScript(()=>{window.__lt=[];new PerformanceObserver(l=>l.getEntries().forEach(e=>window.__lt.push(Math.round(e.duration)))).observe({type:'longtask',buffered:true})});
 if(opt.cpu)await c.send('Emulation.setCPUThrottlingRate',{rate:opt.cpu});
 if(opt.net)await c.send('Network.emulateNetworkConditions',{offline:false,latency:opt.net.lat,downloadThroughput:opt.net.down,uploadThroughput:opt.net.up??opt.net.down});
 const m=async()=>Object.fromEntries((await c.send('Performance.getMetrics')).metrics.map(x=>[x.name,x.value]));
 const lt=()=>page.evaluate(()=>{const x=window.__lt;window.__lt=[];return x});
 const delta=async(label,f)=>{const a=await m();const n=reqs.size;const w=Date.now();await f();const wall=Date.now()-w;await page.waitForTimeout(400);const z=await m();const l=await lt();const rs=[...reqs.values()].slice(n);
  const d=k=>Math.round((z[k]-a[k])*1000);
  console.log(`${label.padEnd(34)} script ${d('ScriptDuration')} style ${d('RecalcStyleDuration')} layout ${d('LayoutDuration')} task ${d('TaskDuration')} ms | nodes ${z.Nodes} heapMB ${(z.JSHeapUsedSize/1e6).toFixed(0)} | reqs ${rs.length} bytes ${rs.reduce((s,r)=>s+(r.bytes||0),0)} | longest ${Math.max(0,...l)} n${l.length} | wall ${wall}`);return rs};
 return {b,ctx,page,c,reqs,m,delta,lt};
}

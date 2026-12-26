// counts.mjs <n> [cpu]: counts and script times of the span tree of a trace of n spans. BASE=<url of a viewer>
import {open,base,tid} from './h.mjs';
const n=+process.argv[2],cpu=+(process.argv[3]||1);const label=process.env.LABEL??'';
const {b,page,c}=await open({cpu});const url=`${base}/#/trace/${tid(n)}`;
const M=async()=>Object.fromEntries((await c.send('Performance.getMetrics')).metrics.map(x=>[x.name,x.value]));
const more=()=>page.evaluate(()=>{const x=[...document.querySelectorAll('button')].find(x=>/^(Show .* more of|Loading)/.test(x.textContent));if(x&&!x.disabled)x.click();return !!x});
const lt=()=>page.evaluate(()=>{const x=window.__lt;window.__lt=[];return Math.max(0,...x)});
let a=await M();await page.goto(url);await page.waitForSelector('[data-testid=span-row]',{timeout:120000});await page.waitForSelector('[data-testid=span-detail]',{timeout:120000});await page.waitForTimeout(600);let z=await M();
const openMs=Math.round((z.TaskDuration-a.TaskDuration)*1000),openLong=await lt();
if(n>2000)while(await more())await page.waitForTimeout(100);await page.waitForTimeout(600);await lt();
await page.evaluate(()=>document.querySelector('[data-testid=span-tree]').focus({preventScroll:true}));
a=await M();for(let i=0;i<10;i++)await page.keyboard.press('ArrowDown');await page.waitForTimeout(400);z=await M();
const script=Math.round((z.ScriptDuration-a.ScriptDuration)*1000),long=await lt(),nodes=z.Nodes,rows=await page.locator('[data-testid=span-row]').count();
// the rows that render for 10 more presses: calls of the function that makes a row (V8's precise coverage; after the times, it slows the page)
await c.send('Profiler.enable');await c.send('Debugger.enable');await c.send('Profiler.startPreciseCoverage',{callCount:true,detailed:false});await c.send('Profiler.takePreciseCoverage');
for(let i=0;i<10;i++){await page.keyboard.press('ArrowDown');await page.waitForTimeout(cpu*60+n/60)}
const cov=(await c.send('Profiler.takePreciseCoverage')).result.find(r=>/TracePage/.test(r.url));const src=(await c.send('Debugger.getScriptSource',{scriptId:cov.scriptId})).scriptSource;
const f=cov.functions.filter(f=>src.slice(f.ranges[0].startOffset,f.ranges[0].endOffset).includes('span-row')&&f.ranges[0].count>0).sort((x,y)=>(x.ranges[0].endOffset-x.ranges[0].startOffset)-(y.ranges[0].endOffset-y.ranges[0].startOffset))[0];
console.log(`${label.padEnd(4)} ${String(n).padStart(6)} spans, CPU/${cpu}: rows in the page ${rows}, DOM nodes ${nodes}, rows rendered for 10 ArrowDown ${f?.ranges[0].count??0} | hints: open ${openMs} ms of work (longest task ${openLong}), 10 ArrowDown ${script} ms of script (longest task ${long})`);
await b.close();

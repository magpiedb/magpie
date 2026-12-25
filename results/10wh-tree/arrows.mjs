// does the view follow the arrow keys? n runs of each viewer: link to a span, wait, press, read scrollTop over time
import {createRequire} from 'node:module';const {chromium}=createRequire('/opt/node22/lib/node_modules/x.js')('playwright');
const [n,wait,...bases]=process.argv.slice(2);const b=await chromium.launch();
for(const base of bases){const r=[];for(let k=0;k<6;k++){const p=await b.newPage({viewport:{width:1300,height:900}});await p.goto(`${base}/#/trace/${(0xaaa00000+ +n).toString(16).padStart(32,'0')}?span=%22${(100+1).toString(16).padStart(16,'0')}%22`);await p.waitForSelector('[data-testid=span-detail]');await p.waitForTimeout(+wait);
 await p.evaluate(()=>document.querySelector('[data-testid=span-tree]').focus({preventScroll:true}));const a=[];for(let i=0;i<3;i++){await p.keyboard.press('ArrowDown');await p.waitForTimeout(300);a.push(await p.evaluate(()=>document.querySelector('section[aria-label="Span tree"]').scrollTop))}
 // hold: 40 presses
 for(let i=0;i<40;i++){await p.keyboard.press('ArrowDown');await p.waitForTimeout(30)}await p.waitForTimeout(300);
 a.push(await p.evaluate(()=>{const s=document.querySelector('section[aria-label="Span tree"]').getBoundingClientRect(),e=document.querySelector('[data-testid=span-row][aria-selected=true]').getBoundingClientRect();return e.bottom<=s.bottom+1&&e.top>=s.top-1?'visible':'NOT visible'}));r.push(a.join(' '));await p.close()}console.log(n,wait,base,r)}
await b.close();

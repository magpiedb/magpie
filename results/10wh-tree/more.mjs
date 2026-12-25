import {createRequire} from 'node:module';import {writeFileSync} from 'node:fs';const {chromium}=createRequire('/opt/node22/lib/node_modules/x.js')('playwright');
const b=await chromium.launch();const T=n=>(0xaaa00000+n).toString(16).padStart(32,'0');const A='section[aria-label="Span tree"]';
for(const [v,base] of [['old',process.argv[2]],['new',process.argv[3]]]){
 const p=await b.newPage({viewport:{width:1300,height:900}});await p.goto(`${base}/#/trace/${T(2000)}`);await p.waitForSelector('[data-testid=span-detail]');
 await p.evaluate(s=>{document.querySelector(s).scrollTop=36000},A);await p.waitForTimeout(400);
 for(const [k,o] of Object.entries({a4:{format:'A4'},a3small:{format:'A3',scale:0.3}}))writeFileSync(`print-${k}-${v}.pdf`,await p.pdf(o));
 const c=await p.context().newCDPSession(p);await c.send('Emulation.setCPUThrottlingRate',{rate:6});
 // blank frames: at each animation frame, is the middle of the visible part a row? while the position jumps
 const blanks=await p.evaluate(async s=>{const a=document.querySelector(s),r=a.getBoundingClientRect();let bad=0,n=0;for(let i=0;i<60;i++){a.scrollTop=(i*7919)%70000;await new Promise(q=>requestAnimationFrame(()=>{const m=new MessageChannel();m.port1.onmessage=q;m.port2.postMessage(0)}));n++;for(const y of [60,300,r.height-20])if(!document.elementFromPoint(r.x+100,r.y+y)?.closest('[data-testid=span-row]'))bad++}return `${bad} of ${n*3} points blank after a painted frame`},A);
 console.log(v,'jumps of the scroll position, CPU/6:',blanks);
 const ax=await c.send('Accessibility.getFullAXTree');const o=ax.nodes.filter(n=>n.role?.value==='option');const g=(n,k)=>n.properties?.find(p=>p.name===k)?.value?.value;
 console.log(v,'options',o.length,'roles in the list',[...new Set(ax.nodes.filter(n=>n.role?.value==='listbox').flatMap(l=>l.childIds.map(i=>ax.nodes.find(x=>x.nodeId===i)?.role?.value)))].join());
 console.log(v,'attrs',await p.evaluate(()=>{const e=document.querySelectorAll('[data-testid=span-row]');const x=e[5];return [x.getAttribute('aria-posinset'),x.getAttribute('aria-setsize')].join('/')}));
 await p.close()}
await b.close();

// cmp.mjs <old url> <new url>: the same steps on both viewers; after each: scroll position, visible rows, selection, focus and the pixels.
import {createRequire} from 'node:module';import {createHash} from 'node:crypto';import {mkdirSync,writeFileSync} from 'node:fs';
const {chromium}=createRequire('/opt/node22/lib/node_modules/x.js')('playwright');
const [A,B]=process.argv.slice(2);const out=process.env.SHOTS;const tid=n=>(0xaaa00000+n).toString(16).padStart(32,'0');const id=i=>(i+1).toString(16).padStart(16,'0');
const browser=await chromium.launch();let bad=0,n=0;
async function mk(base,opt){const ctx=await browser.newContext({viewport:{width:1440,height:900},deviceScaleFactor:2,...opt});const p=await ctx.newPage();p.base=base;p.errs=[];p.on('pageerror',e=>p.errs.push(e.message));p.on('console',m=>m.type()==='error'&&!/ERR_INTERNET|Failed to load/.test(m.text())&&p.errs.push(m.text()));
 // the "time took" words do not appear on this page; animations off
 await p.emulateMedia({reducedMotion:'reduce'});if(process.env.CPU)await (await ctx.newCDPSession(p)).send('Emulation.setCPUThrottlingRate',{rate:+process.env.CPU});return p}
const state=p=>p.evaluate(()=>{const a=document.querySelector('section[aria-label="Span tree"]');const r=a.getBoundingClientRect();const rows=[...a.querySelectorAll('[data-testid=span-row]')].map(e=>[e,e.getBoundingClientRect()]).filter(([,b])=>b.bottom>r.top&&b.top<r.bottom);
 return {top:Math.round(a.scrollTop*4)/4,height:a.scrollHeight,win:scrollY,focus:document.activeElement?.dataset?.testid??document.activeElement?.tagName,sel:a.querySelector('[aria-selected=true]')?.dataset.span,visible:rows.map(([e,b])=>[e.dataset.span,Math.round((b.top-r.top)*8)/8,e.textContent,e.title]),url:location.hash}});
async function step(ps,name,f){n++;const st=[],sh=[];for(const p of ps){await f(p);await p.mouse.move(1400,5);await p.waitForTimeout(process.env.CPU?2500:450);st.push(JSON.stringify(await state(p)));sh.push(await p.screenshot({animations:'disabled',caret:'hide'}))}
 const s=st[0]===st[1],px=sh[0].equals(sh[1]);if(!s||!px||ps.some(p=>p.errs.length))bad++;const j=JSON.parse(st[1]);
 console.log(`${s?'same':'DIFF'} state, ${px?'same':'DIFF'} pixels  ${name}  (top ${j.top}, ${j.visible.length} rows, rows in the DOM ${await Promise.all(ps.map(p=>p.locator('[data-testid=span-row]').count()))}) ${ps.flatMap(p=>p.errs).join(';')}`);
 if(!s){const a=JSON.parse(st[0]);for(const k in a)if(JSON.stringify(a[k])!==JSON.stringify(j[k]))console.log('   ',k,JSON.stringify(a[k]).slice(0,200),'|',JSON.stringify(j[k]).slice(0,200))}
 if(out){mkdirSync(out,{recursive:true});const f=name.replace(/[^a-z0-9]+/gi,'-');writeFileSync(`${out}/${f}-old.png`,sh[0]);writeFileSync(`${out}/${f}-new.png`,sh[1])}}
const area='section[aria-label="Span tree"]';
const keys=(k,c)=>async p=>{await p.evaluate(()=>document.querySelector('[data-testid=span-tree]').focus({preventScroll:true}));for(let i=0;i<c;i++){await p.keyboard.press(k);await p.waitForTimeout(250)}};
const scroll=y=>p=>p.evaluate(([s,y])=>{const a=document.querySelector(s);a.scrollTop=y<0?a.scrollHeight:y},[area,y]);
const go=(h)=>async p=>{await p.goto('about:blank');await p.goto(p.base+'/#'+h);await p.waitForSelector('[data-testid=span-detail]');await p.waitForLoadState('networkidle')};
const clickAt=y=>async p=>{const b=await p.locator(area).boundingBox();await p.mouse.click(b.x+150,b.y+y)};
for(const [sz,opt] of process.env.SHOTSET?[[100,{}],[2000,{}],[2000,{colorScheme:"dark"}]]:process.env.ONLY?[]:[[100,{}],[500,{}],[2000,{}],[2000,{colorScheme:'dark',viewport:{width:1000,height:640}}]]){
 const ps=[await mk(A,opt),await mk(B,opt)];const N=`${sz}${opt.colorScheme?' dark small window':''}: `;
 await step(ps,N+'open',go(`/trace/${tid(sz)}`));
 await step(ps,N+'ArrowDown x5',keys('ArrowDown',5));
 await step(ps,N+'ArrowDown x25 past the end of the view',keys('ArrowDown',25));
 await step(ps,N+'scroll to the middle',scroll(sz*18));
 await step(ps,N+'click a row',clickAt(300));
 await step(ps,N+'ArrowUp x12',keys('ArrowUp',12));
 await step(ps,N+'scroll far away',scroll(100));
 await step(ps,N+'ArrowDown brings the selected row back',keys('ArrowDown',1));
 await step(ps,N+'wheel',async p=>{const b=await p.locator(area).boundingBox();await p.mouse.move(b.x+150,b.y+200);await p.mouse.wheel(0,-777)});
 await step(ps,N+'scroll to the end',scroll(-1));
 await step(ps,N+'larger font of the browser',async p=>{await p.evaluate(()=>{document.documentElement.style.fontSize='17.3px'});await p.waitForTimeout(100);await scroll(sz*20)(p)});
 await step(ps,N+'ArrowDown with it',keys('ArrowDown',2));
 await step(ps,N+'usual font again',p=>p.evaluate(()=>{document.documentElement.style.fontSize=''}));
 await step(ps,N+'resize',async p=>{await p.setViewportSize({width:1300,height:1400})});
 await step(ps,N+'link to a span far down',go(`/trace/${tid(sz)}?span=%22${id(sz-50)}%22`));
 await step(ps,N+'ArrowUp from it',keys('ArrowUp',1));
 await step(ps,N+'link with a search',go(`/trace/${tid(sz)}?q=refund&span=%22${id(sz>>1)}%22`));
 await step(ps,N+'ArrowDown from it',keys('ArrowDown',1));
 await step(ps,N+'click the last row, then ArrowDown',async p=>{await scroll(-1)(p);await p.waitForTimeout(200);await p.locator('[data-testid=span-row]').last().click();await keys('ArrowDown',2)(p)});
 await step(ps,N+'list and Back',async p=>{await scroll(sz*18)(p);await p.waitForTimeout(300);await p.getByRole('link',{name:'Traces'}).first().click();await p.waitForSelector('[data-testid=trace-row]');await p.goBack();await p.waitForSelector('[data-testid=span-detail]')});
 for(const p of ps)await p.context().close();
}
{// a trace that grows while the reader is in the middle: 700 more spans under an early parent, by a refetch
 for(const sz of [200,500,2000]){const ps=[await mk(A,{}),await mk(B,{})];
 for(const p of ps){p.grown=false;await p.route(/\/spans\?limit/,async r=>{const x=await r.fetch();const j=await x.json();if(p.grown&&!/cursor/.test(r.request().url())){const s=j.spans[1];for(let i=0;i<p.grown;i++)j.spans.push({...s,spanId:'new'+i,parentSpanId:s.spanId,name:'new step '+i});j.count+=p.grown}await r.fulfill({response:x,json:j})})}
 await step(ps,`grow ${sz}: open`,go(`/trace/${tid(sz)}`));
 await step(ps,`grow ${sz}: scroll to the middle`,async p=>{await scroll(sz*18+7)(p);await clickAt(250)(p)});
 for(const g of [3,703])await step(ps,`grow ${sz}: ${g} spans above`,async p=>{await p.waitForTimeout(5200);p.grown=g;const w=p.waitForResponse(/\/spans\?limit/);await p.context().setOffline(true);await p.context().setOffline(false);await w;await p.waitForTimeout(300)});
 for(const p of ps)await p.context().close()}}
{const ps=[await mk(A,{}),await mk(B,{})];// Show more
 await step(ps,'10000: open',go(`/trace/${tid(10000)}`));
 await step(ps,'10000: Show more x1 from the end',async p=>{await scroll(-1)(p);await p.waitForTimeout(200);const h=await p.evaluate(s=>document.querySelector(s).scrollHeight,area);await p.getByRole('button',{name:/^Show .* more of/}).click();await p.waitForFunction(([s,h])=>document.querySelector(s).scrollHeight>h,[area,h]);});
 await step(ps,'10000: ArrowDown',keys('ArrowDown',2));
 await step(ps,'10000: link to a span of a later page',go(`/trace/${tid(10000)}?span=%22${id(9000)}%22`));
 await step(ps,'10000: ArrowDown with a selected span that is not loaded',keys('ArrowDown',1));
 for(const p of ps)await p.context().close()}
await browser.close();console.log(`${bad?'FAIL':'OK'}: ${bad} of ${n} steps differ`);process.exit(bad?1:0);

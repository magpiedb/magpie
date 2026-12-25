const base=process.argv[2];
const W='refund policy order customer agent search the tool result error payment invoice shipping window account update history token limit context answer question document retrieval vector model latency budget weekly report summary system user assistant data table column row value'.split(' ');
let seed=7;const r=()=>(seed=(seed*1103515245+12345)&0x7fffffff)/0x7fffffff;
const txt=n=>{let s='';while(s.length<n)s+=W[Math.floor(r()*W.length)]+(r()<.1?'. ':' ');return s.slice(0,n)};
const hex=(n,w)=>n.toString(16).padStart(w,'0');
const now=Date.now()-3600e3;
const at=(k,v)=>({key:k,value:typeof v==='number'?{intValue:String(v)}:{stringValue:v}});
async function send(tid,spans){
 const body=JSON.stringify({resourceSpans:[{resource:{attributes:[at('service.name','shop-agent')]},scopeSpans:[{spans}]}]});
 const x=await fetch(base+'/v1/traces',{method:'POST',headers:{'content-type':'application/json'},body});
 if(!x.ok)throw new Error(x.status+await x.text());
}
function span(tid,i,parent,name,kind,inp,out,extra=[]){
 const s=BigInt(Math.floor(now))*1000000n+BigInt(i)*7000000n;
 return {traceId:tid,spanId:hex(i+1,16),parentSpanId:parent,name,kind:1,startTimeUnixNano:String(s),endTimeUnixNano:String(s+BigInt(Math.floor(r()*3e9))),
 attributes:[at('gen_ai.operation.name',kind),...(kind==='chat'?[at('gen_ai.request.model','gpt-4o'),at('gen_ai.usage.input_tokens',1200+i%700),at('gen_ai.usage.output_tokens',100+i%90)]:[]),
 ...(kind==='execute_tool'?[at('gen_ai.tool.name',name)]:[]),at('input.value',inp),at('output.value',out),...extra],status:i%37==0?{code:2,message:'timeout'}:{}};
}
async function trace(tid,n){
 for(let b=0;b<n;b+=1000){const ss=[];
  for(let i=b;i<Math.min(n,b+1000);i++){
   const root=i===0,k=root?'invoke_agent':i%3==1?'chat':'execute_tool';
   ss.push(span(tid,i,root?undefined:(i%10===1?hex(1,16):hex(i-(i-1)%10,16)),root?'run '+n:k==='chat'?'chat gpt-4o':'search_orders_'+i%7,k,'user: '+txt(300),txt(200)));
  } await send(tid,ss);}
}
for(const n of (process.env.BIG?[100,500,2000,10000,50000]:[100,2000])) await trace(hex(0xaaa00000+n,32),n);
console.log('ok');

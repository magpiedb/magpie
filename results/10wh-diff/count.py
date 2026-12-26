# count.py <binary> <store> <a> <b> <maxSteps> : instructions of one warm diff (valgrind callgrind), sha256 of the answer
import sys,subprocess,re,time,json,http.client,signal,tempfile,os,hashlib
bin,d,a,b,n=sys.argv[1:]; t=tempfile.mkdtemp(dir=os.path.dirname(os.path.abspath(__file__))); out=t+'/cg'
log=open(t+'/log','w+')
p=subprocess.Popen(['valgrind','--tool=callgrind','--instr-atstart=no','--callgrind-out-file='+out,bin,'--dir',d,'--http-addr','127.0.0.1:0','--grpc-addr','127.0.0.1:0','--no-mcp','--no-ui'],stdout=log,stderr=log)
while not (m:=re.findall(r'http://127\.0\.0\.1:(\d+)',open(t+'/log').read())): time.sleep(.3); assert p.poll() is None,open(t+'/log').read()
c=http.client.HTTPConnection('127.0.0.1',int(m[-1]),timeout=900); q=json.dumps({'a':a,'b':b,'maxSteps':int(n)})
def ask():
    c.request('POST','/v1/traces/diff',q,{'content-type':'application/json'}); r=c.getresponse(); x=r.read(); assert r.status==200,x[:300]; return x
ask(); subprocess.run(['callgrind_control','-i','on',str(p.pid)],capture_output=True,check=True); x=ask()
subprocess.run(['callgrind_control','-i','off',str(p.pid)],capture_output=True); p.send_signal(signal.SIGTERM); p.wait()
ir=sum(int(l.split()[1]) for l in open(out) if l.startswith(('totals:',)))
if not ir: ir=sum(int(l.split()[1]) for l in open(out) if l.startswith('summary:'))
j=json.loads(x); print(f"{ir:>16,} instructions  steps {j['a']['stepCount']}+{j['b']['stepCount']} of {j['a']['spanCount']}+{j['b']['spanCount']}  sha256 {hashlib.sha256(x).hexdigest()[:16]}  {os.path.basename(d)} maxSteps {n}",flush=True)
os.system('rm -r '+t)

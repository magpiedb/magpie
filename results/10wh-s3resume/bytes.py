# python3 bytes.py <magpie-server old> <magpie-server new> [mode ...]
# The bytes of the files that a writer sends to a stub of S3 (counts, no times), in four modes. The state before each run: a store of 503 MB is in
# the bucket, and its folder has merged its segments since (about 412 MB of new files), so the server has all of them to send at its start.
from lib import *
import lib,shutil,tempfile
T=tempfile.mkdtemp(prefix='s3resume-'); st=Stub(); SECS=float(os.environ.get('SECS','12'))
A=lambda d:['--dir',d,'--durability','none']; S=['--s3','s3://b/p','--s3-endpoint',st.url,'--s3-lease','2s','--s3-upload-interval','1s']
puts=lambda r:[x for x in r if 'seg/' in x['K'] and x['M']=='PUT']
def run(name,mode):
    shutil.copytree(T+'/base',T+'/s'); st.ctl(restore=1); w=None
    try:
        # A line of 30 MB/s for each connection, so that "the middle" is a time in which something can happen.
        st.ctl(bw=30000000 if mode=='outage' else 5000000 if mode=='thin' else 0)
        if mode in('refused','thin'): st.ctl(cutn=10**6,cutm='PUT',cutk='.pos',cutat=1000)
        if mode=='cut': st.ctl(cutn=3,cutm='PUT',cutk='.store',cutat=1000000)
        w=Srv(A(T+'/s')+S,'bytes'); r=[]; e=None
        if mode=='outage':
            while sum(x['In'] for x in puts(r))<float(os.environ.get('OUTAGE_AT_MB','150'))*1e6: r+=st.take(); time.sleep(.02)
            st.ctl(cutn=10**6,cutm='PUT',cutk='/',cutat=0)
        if mode in('refused','outage','thin'):
            time.sleep(SECS); e=w.q('/v1/storage')['lastError']; st.ctl(cutn=0,cutm='X',cutk='X',cutat=0,bw=0)
        quiet=time.time()
        while time.time()-quiet<3:
            time.sleep(.2); n=st.take(); r+=n; s=w.q('/v1/storage')
            if puts(n) or s['lastError'] or s['notUploadedForMs'] or not s['uploads']: quiet=time.time()
        ok=[x for x in puts(r) if x['S']==200]; c={}
        for x in ok: k=re.sub('uploadId=[^&]*','',x['K']); c[k]=c.get(k,0)+1
        l=op.open(st.url+'/b?list-type=2&prefix=p/').read().decode(); size={k:int(n) for k,n in re.findall(r'<Key>([^<]*)</Key>.*?<Size>(\d+)</Size>',l)}
        m=json.loads(op.open(st.url+'/b/'+max(k for k in size if 'manifest/' in k)).read())
        bad=[f for f,a in m['files'].items() if size.get('p/'+a['key'])!=a['size']]
        print(json.dumps(dict(server=name,mode=mode,uploadedBytesMB=round(s['uploadedBytes']/1e6,1),uploadedFiles=s['uploadedFiles'],takenByTheServiceMB=round(sum(x['In'] for x in ok)/1e6,1),receivedMB=round(sum(x['In'] for x in puts(r))/1e6,1),putsTaken=len(ok),mostTimesOnePut=max(c.values()),lists=sum(1 for x in r if x['M']=='GET' and 'list-type' in x['K']),manifestFiles=len(m['files']),missingOrWrongSize=len(bad),errorDuringTheFailure=e)),flush=True)
        assert not bad and not s['lastError']
    finally:
        if w: w.p.kill(); w.p.wait()
        st.ctl(cutn=0,cutm='X',cutk='X',cutat=0,bw=0); shutil.rmtree(T+'/s')
try:
    old,new=[os.path.realpath(p) for p in sys.argv[1:3]]
    shutil.copytree('/tmp/hunt/stores/small',T+'/base'); lib.BIN=old
    w=Srv(A(T+'/base')+S,'prep'); w.p.kill(); w.p.wait(); st.ctl(save=1)
    w=Srv(A(T+'/base'),'prep2'); base=w.cpu(); idle=time.time()   # no bucket: the merges
    while time.time()-idle<4:
        time.sleep(.5); c=w.cpu()
        if c-base>.1: base,idle=c,time.time()
    w.stop()
    for mode in sys.argv[3:] or ['none','refused','outage','cut']:
        for name,b in (('old',old),('new',new)): lib.BIN=b; run(name,mode)
finally:
    st.p.kill(); shutil.rmtree(T,ignore_errors=True)

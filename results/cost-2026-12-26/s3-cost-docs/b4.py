# Files per upload with real upload intervals and steady small writes: four writers on one MinIO.
# python3 b4.py <magpie-server> <minio> <work folder> <seconds>
import sys,threading; from rig import *
R=Rig('b4'); out=[]
def one(name,interval,every,secs,spans):
    hp,log,p=R.server(name,['--dir',f'{R.root}/{name}','--s3-upload-interval',interval],prefix=name)
    end=time.time()+secs; nxt=0; mark=[]
    while time.time()<end:
        R.write(hp,spans); time.sleep(every)
        if time.time()>nxt:
            j=R.get(hp,'/v1/storage'); mark.append((round(secs-(end-time.time())),j['uploads'],j['uploadedFiles'],j['uploadedBytes'],j['wire']['put'],j['leaseRenewals'])); nxt=time.time()+60
    j=R.get(hp,'/v1/storage')
    out.append({'case':name,'interval':interval,'writes_every_s':every,'spans':spans,'secs':secs,'uploads':j['uploads'],'uploadedFiles':j['uploadedFiles'],'files_per_upload':round(j['uploadedFiles']/j['uploads'],2),'bytes':j['uploadedBytes'],'wire':j['wire'],'marks':mark}); print(json.dumps(out[-1]),flush=True)
S=int(sys.argv[4])
ts=[threading.Thread(target=one,args=a) for a in [('ten','10s',1,S,5),('thirty','30s',1,S,5),('ten_fast','10s',.1,S,5),('ten_slow','10s',9,S,5)]]
[t.start() for t in ts];[t.join() for t in ts]; R.end()

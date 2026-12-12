import http.client, json, subprocess, shutil, time, sys
NEW=sys.argv[1]
q=[json.loads(l) for l in open('data/more-queries.jsonl')][612]['arg']
for r in range(6):
    shutil.rmtree('work-pre/q612', ignore_errors=True); shutil.copytree('stores/srv010','work-pre/q612')
    p=subprocess.run(['bash','scripts/srv.sh',NEW,'work-pre/q612.log','24710','--dir','work-pre/q612','--mask','data/mask.json','--prices','data/prices.json','--durability','os','--pieces'],capture_output=True,text=True).stdout.strip()
    subprocess.run([sys.executable,'-I','scripts/drv_http.py','http://127.0.0.1:24710','-','data/more-otlp.jsonl','/dev/null'],check=True)
    t0=time.time(); c=http.client.HTTPConnection('127.0.0.1',24710); seen=[]
    while time.time()-t0<4:
        c.request('POST','/v1/traces/find',json.dumps(q),{'content-type':'application/json'}); n=json.loads(c.getresponse().read())['count']
        if not seen or seen[-1][1]!=n: seen.append((round(time.time()-t0,2),n))
        time.sleep(.02)
    subprocess.run(['kill',p]); 
    while subprocess.run(['kill','-0',p],capture_output=True).returncode==0: time.sleep(.1)
    print(r,'seconds after the last answered write, count:',seen,flush=True)

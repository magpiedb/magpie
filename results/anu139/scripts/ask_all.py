"""ask_all.py <port> <questions>: asks each question over a new connection; prints the ones whose connection the server closed."""
import http.client, json, sys
R={"findSessions":"/v1/sessions/find","count":"/v1/count","search":"/v1/search","findTraces":"/v1/traces/find","aggregate":"/v1/aggregate","aggregateScores":"/v1/scores/aggregate"}
bad=[];n=0
for i,l in enumerate(open(sys.argv[2])):
    q=json.loads(l)
    if q['call'] not in R: continue
    b={"filter":q['arg']} if q['call']=='count' else q['arg']; n+=1
    c=http.client.HTTPConnection('127.0.0.1',int(sys.argv[1]),timeout=30)
    try: c.request('POST',R[q['call']],json.dumps(b),{'content-type':'application/json'}); r=c.getresponse(); r.read(); assert r.status in (200,400),(r.status,R[q['call']])
    except (http.client.RemoteDisconnected,ConnectionError) as e: bad.append(i)
print(n,'asked; closed:',len(bad),bad[:60])

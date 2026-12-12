# The answers of the cases in kinds, fields and counts: no text of the data.
import json,sys,glob,os
d=sys.argv[1]; out=[]
for p in sorted(glob.glob(d+'/*.json')):
    w=json.load(open(p)); s,c=os.path.basename(p)[:-5].split('-',1)
    f=lambda f:{'kind':f['kind'],'parts':[{'kind':x['kind'],'field':x['field'].split('.')[0],**({'words':x['words']} if x.get('words') else {})} for x in f['parts']],'a':f['a']['with'],'b':f['b']['with'],'inside':f['inside'],'folded':f['folded']}
    any_=(w['facts']+w['errors']) or [{'a':{'of':None},'b':{'of':None}}]
    r={'set':s,'case':c,'a':any_[0]['a']['of'],'b':any_[0]['b']['of'],'compared':w['compared'],'errors':[f(x) for x in w['errors']],'facts':[f(x) for x in w['facts']],'nothingElse':w['nothingElse'],'notLookedAt':w['notLookedAt'],'notes':w['notes'],'countsCheckedBySlowReader':w['checked'],'work':{k:v for k,v in w['work'].items() if k!='ms'}}
    out.append(r)
print('\n'.join(json.dumps(r) for r in out))

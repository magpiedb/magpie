"""Peak RSS in a longer run: python3 rss-long.py <old magpie-server> <new magpie-server>  (about 5 minutes)."""
import importlib.util, multiprocessing as mp, pathlib, shutil, sys, tempfile
spec=importlib.util.spec_from_file_location("timing",pathlib.Path(__file__).with_name("time.py"));t=importlib.util.module_from_spec(spec);spec.loader.exec_module(t)
def read(p,n):
    c=t.conn(p)
    for _ in range(n): assert t.call(c,*t.BIG)[1]==200
root=tempfile.mkdtemp()
t.make(sys.argv[1],root+"/s")
for cores in ["0","0-3"]:
  for r in range(3):
    for l,binary in [("old",sys.argv[1]),("new",sys.argv[2])]:
      s=t.Server(binary,root+"/s",cores);o=[]
      read(s.port,60);o.append(s.peak_mb())
      for k in (8,8):
        ps=[mp.Process(target=read,args=(s.port,12)) for _ in range(k)];[p.start() for p in ps];[p.join() for p in ps];o.append(s.peak_mb())
      s.stop();print(cores,l,"x1*60, x8*12, x8*12 again:",o,flush=True)
shutil.rmtree(root)

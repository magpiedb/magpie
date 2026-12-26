"""Peak RSS (VmHWM) of a fresh server: 20 reads, one after another, of a trace of 10,000 spans (x1), then 10 reads by
each of 4 clients (processes) at once (x4). Six servers of each binary, in turn, on one store. Memory only: a busy machine is fine.

  python3 rss.py <old magpie-server> <new magpie-server> [cores of the server, default 0]
"""
import importlib.util, json, multiprocessing as mp, pathlib, shutil, statistics, sys, tempfile

spec = importlib.util.spec_from_file_location("timing", pathlib.Path(__file__).with_name("time.py"))
timing = importlib.util.module_from_spec(spec)
spec.loader.exec_module(timing)


def read(port, n):
    c = timing.conn(port)
    for _ in range(n):
        assert timing.call(c, *timing.BIG)[1] == 200


def main(old, new, cores="0"):
    root = tempfile.mkdtemp(prefix="magpie-get-trace-json-")
    try:
        timing.make(old, f"{root}/store")
        got = {"old": {"x1": [], "x4": []}, "new": {"x1": [], "x4": []}}
        for _ in range(6):
            for label, binary in [("old", old), ("new", new)]:
                s = timing.Server(binary, f"{root}/store", cores)
                try:
                    read(s.port, 20)
                    got[label]["x1"].append(s.peak_mb())
                    ts = [mp.Process(target=read, args=(s.port, 10)) for _ in range(4)]
                    [t.start() for t in ts]
                    [t.join() for t in ts]
                    assert all(t.exitcode == 0 for t in ts), "a client failed"
                    got[label]["x4"].append(s.peak_mb())
                finally:
                    s.stop()
        for label, cases in got.items():
            for name, mb in cases.items():
                print(json.dumps({"server": label, "case": f"get_trace {name}", "peak_rss_mb": mb, "median": statistics.median(mb)}))
    finally:
        shutil.rmtree(root)


if __name__ == "__main__":
    main(*sys.argv[1:4])

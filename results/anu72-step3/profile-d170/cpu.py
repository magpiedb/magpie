# CPU seconds of each thread of a process, by its name, read every 0.1 s with proc_pidinfo (libproc); the last value
# of each thread is kept (threads that end keep their last reading). Usage: cpu.py <pid> <out.json>
import ctypes, ctypes.util, json, sys, time, collections
lib = ctypes.CDLL(ctypes.util.find_library('proc'))
PROC_PIDLISTTHREADS, PROC_PIDTHREADINFO = 6, 5
class TI(ctypes.Structure):
    _fields_ = [('user', ctypes.c_uint64), ('system', ctypes.c_uint64), ('cpu_usage', ctypes.c_int32), ('policy', ctypes.c_int32),
                ('run_state', ctypes.c_int32), ('flags', ctypes.c_int32), ('sleep_time', ctypes.c_int32), ('curpri', ctypes.c_int32),
                ('priority', ctypes.c_int32), ('maxpriority', ctypes.c_int32), ('name', ctypes.c_char * 64)]
pid, out = int(sys.argv[1]), sys.argv[2]
seen = {}
buf = (ctypes.c_uint64 * 4096)()
while True:
    n = lib.proc_pidinfo(pid, PROC_PIDLISTTHREADS, 0, buf, ctypes.sizeof(buf))
    if n <= 0:
        break
    for h in buf[: n // 8]:
        ti = TI()
        if lib.proc_pidinfo(pid, PROC_PIDTHREADINFO, ctypes.c_uint64(h), ctypes.byref(ti), ctypes.sizeof(ti)) > 0:
            seen[h] = (ti.name.decode(errors='replace'), (ti.user + ti.system) / 1e9)
    time.sleep(0.1)
json.dump({str(h): v for h, v in seen.items()}, open(out + ".raw", "w"))
by = collections.Counter()
for name, s in seen.values():
    for k in ['magpie-writer', 'thrd-tantivy-index', 'merge_thread', 'segment_updater', 'magpie-search', 'docstore']:
        if k in name:
            name = k
            break
    by[name or 'main (unnamed)'] += s
json.dump(dict(by), open(out, 'w'), indent=1)

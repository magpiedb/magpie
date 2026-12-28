/* LD_PRELOAD for review/crash.sh. Counts the calls that make something durable or visible, over ALL threads, from the
   moment the file "*.mark" is opened. At call STOP_AT the process gets SIGKILL: before the call (STOP_WHEN=before) or
   right after it. With STOP_LOG=<file> it only writes a line for each call. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <signal.h>
#include <stdarg.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/uio.h>
#include <unistd.h>
static atomic_int on, count;
static void step(const char *what, const char *name, int after) {
  static __thread int mine;
  if (!atomic_load(&on)) return;
  const char *log = getenv("STOP_LOG"), *at = getenv("STOP_AT"), *when = getenv("STOP_WHEN");
  if (!after) mine = atomic_fetch_add(&count, 1) + 1;
  if (log && !after) { char b[600]; int n = snprintf(b, sizeof b, "%d %s %s\n", mine, what, name ? name : ""); int (*o)(const char *, int, ...) = dlsym(RTLD_NEXT, "open"); int f = o(log, O_WRONLY | O_APPEND | O_CREAT, 0644); ssize_t (*w)(int, const void *, size_t) = dlsym(RTLD_NEXT, "write"); w(f, b, n); close(f); }
  if (at && mine == atoi(at) && after == !(when && !strcmp(when, "before"))) kill(getpid(), SIGKILL);
}
#define REAL(n) static __typeof__(n) *real; if (!real) real = dlsym(RTLD_NEXT, #n)
int fsync(int f) { REAL(fsync); step("fsync", 0, 0); int r = real(f); step("", 0, 1); return r; }
int fdatasync(int f) { REAL(fdatasync); step("fdatasync", 0, 0); int r = real(f); step("", 0, 1); return r; }
int rename(const char *a, const char *b) { REAL(rename); step("rename", b, 0); int r = real(a, b); step("", 0, 1); return r; }
int unlink(const char *a) { REAL(unlink); step("unlink", a, 0); int r = real(a); step("", 0, 1); return r; }
int unlinkat(int d, const char *a, int f) { REAL(unlinkat); step("unlinkat", a, 0); int r = real(d, a, f); step("", 0, 1); return r; }
int mkdir(const char *a, mode_t m) { REAL(mkdir); step("mkdir", a, 0); int r = real(a, m); step("", 0, 1); return r; }
ssize_t write(int f, const void *b, size_t n) { REAL(write); if (f < 3) return real(f, b, n); step("write", 0, 0); ssize_t r = real(f, b, n); step("", 0, 1); return r; }
static int opened(int (*real)(const char *, int, ...), const char *p, int fl, int m) {
  int c = fl & O_CREAT;
  if (c) step("create", p, 0);
  int r = real(p, fl, m);
  if (c) step("", 0, 1);
  size_t n = strlen(p);
  if (n > 5 && !strcmp(p + n - 5, ".mark")) atomic_store(&on, 1);
  return r;
}
int open(const char *p, int fl, ...) { va_list v; va_start(v, fl); int m = va_arg(v, int); va_end(v); static int (*real)(const char *, int, ...); if (!real) real = dlsym(RTLD_NEXT, "open"); return opened(real, p, fl, m); }
int open64(const char *p, int fl, ...) { va_list v; va_start(v, fl); int m = va_arg(v, int); va_end(v); static int (*real)(const char *, int, ...); if (!real) real = dlsym(RTLD_NEXT, "open64"); return opened(real, p, fl, m); }

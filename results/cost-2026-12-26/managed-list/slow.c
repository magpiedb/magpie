#define _GNU_SOURCE
#include <unistd.h>
#include <stdlib.h>
#include <sys/syscall.h>
static void w(){static int u=-1; if(u<0){char*e=getenv("SLOW_US");u=e?atoi(e):0;} usleep(u);}
int fsync(int f){int r=syscall(SYS_fsync,f);w();return r;}
int fdatasync(int f){int r=syscall(SYS_fdatasync,f);w();return r;}

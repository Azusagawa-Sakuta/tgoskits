/* Trace the GNU tar ARM64 call sites without modifying their return values. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <stdio.h>
#include <unistd.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <dlfcn.h>

struct how { uint64_t flags, mode, resolve; };
typedef long (*sys_fn)(long, long, long, long, long, long, long);
long trace_call(long n, long a, long b, long c, long d, long e, long f) __asm__("syscall");
long trace_call(long n, long a, long b, long c, long d, long e, long f) {
    sys_fn real = (sys_fn)dlsym(RTLD_NEXT,"syscall");
    long r=real(n,a,b,c,d,e,f);
    int saved=errno;
    if(n==SYS_openat2) {
        struct how *how=(struct how*)c;
        dprintf(2,"TRACE openat2(%d,%s,flags=%#lx,mode=%lo,resolve=%#lx,%ld)=%ld errno=%d\n",
            (int)a,(char*)b,how->flags,how->mode,how->resolve,d,r,r<0?saved:0);
    }
    errno=saved;
    return r;
}
int mkdirat(int fd, const char *path, mode_t mode) {
    int (*real)(int,const char*,mode_t)=dlsym(RTLD_NEXT,"mkdirat");
    int r=real(fd,path,mode);
    int saved=errno;
    dprintf(2,"TRACE mkdirat(%d,%s,%04o)=%d errno=%d\n",fd,path,mode,r,r<0?saved:0);
    errno=saved;
    return r;
}
int fchmodat(int fd, const char *path, mode_t mode, int flags) {
    int (*real)(int,const char*,mode_t,int)=dlsym(RTLD_NEXT,"fchmodat");
    int r=real(fd,path,mode,flags);
    int saved=errno;
    dprintf(2,"TRACE libc fchmodat(%d,%s,%04o,%#x)=%d errno=%d\n",fd,path,mode,flags,r,r<0?saved:0);
    errno=saved;
    return r;
}

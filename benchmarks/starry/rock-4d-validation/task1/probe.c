#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <unistd.h>
#ifndef SYS_fchmodat2
#define SYS_fchmodat2 452
#endif
static int failed;
#define VERIFY(c) do {errno=0; if (!(c)) {printf("FAIL %s errno=%d\n",#c,errno); failed++;} else printf("PASS %s\n",#c);} while (0)
static int mode(const char *name) { struct stat st; return stat(name,&st)<0?-1:(int)(st.st_mode&07777); }
int main(void) {
    char d[]="/tmp/r4extra.XXXXXX";
    if (!mkdtemp(d)||chdir(d))return 2;
    VERIFY(mkdir("mnt",0700)==0);
    int fd=open("mnt",O_PATH|O_DIRECTORY);
    VERIFY(syscall(SYS_fchmodat2,fd,"",0711,AT_EMPTY_PATH)==0 && mode("mnt")==0711);
    close(fd);
    VERIFY(symlink("mnt","link")==0);
    VERIFY(syscall(SYS_fchmodat2,AT_FDCWD,"link",0700,AT_SYMLINK_NOFOLLOW)==-1 && errno==EOPNOTSUPP);
    unlink("link");
    rmdir("mnt");chdir("/");rmdir(d);
    printf("EXTRA_ABI_FAILURES=%d\n",failed);
    return failed!=0;
}

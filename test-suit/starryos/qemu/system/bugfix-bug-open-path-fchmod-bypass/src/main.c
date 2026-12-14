/* Direct fchmod rejects O_PATH. A proc fd link instead names the pinned inode. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#include <sys/syscall.h>

int main(void)
{
    const char *file = "/tmp/bug_path_fchmod_bypass";
    unlink(file);
    int fd0 = open(file, O_CREAT | O_WRONLY, 0644);
    if (fd0 < 0) { perror("setup"); return 1; }
    close(fd0);

    int fd = open(file, O_PATH);
    if (fd < 0) {
        printf("FAIL: open(file, O_PATH) -> -1 errno=%d (%s)\n", errno, strerror(errno));
        unlink(file);
        return 1;
    }

    errno = 0;
    int rc = syscall(SYS_fchmod, fd, 0600);
    int ok;
    if (rc == -1 && errno == EBADF) {
        printf("PASS: fchmod(O_PATH fd) -> -1 EBADF\n");
        ok = 1;
    } else {
        struct stat st;
        stat(file, &st);
        printf("FAIL: fchmod returned %d errno=%d (%s); file mode now %04o\n",
               rc, errno, strerror(errno), (unsigned)(st.st_mode & 07777));
        ok = 0;
    }

    char link[64];
    snprintf(link, sizeof(link), "/proc/self/fd/%d", fd);
    struct stat st;
    if (unlink(file) || syscall(SYS_fchmodat, AT_FDCWD, link, 0750) ||
        fstat(fd, &st) || (st.st_mode & 07777) != 0750) {
        perror("FAIL: chmod through an unlinked O_PATH fd");
        ok = 0;
    } else {
        puts("PASS: proc fd chmod updates the original inode");
    }
    close(fd);
    if (symlink("missing", file))
        return 1;
    fd = open(file, O_PATH | O_NOFOLLOW);
    snprintf(link, sizeof(link), "/proc/self/fd/%d", fd);
    if (fd < 0 || syscall(SYS_fchmodat, AT_FDCWD, link, 0750) != -1 ||
        errno != EOPNOTSUPP) {
        perror("FAIL: chmod on a pinned symlink");
        ok = 0;
    }
    close(fd);
    unlink(file);
    return ok ? 0 : 1;
}

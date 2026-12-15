/* Direct fchmod rejects O_PATH. A proc fd link instead names the pinned inode. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
#include <sys/syscall.h>

static int check_noncanonical(int fd, const char *prefix)
{
    char path[64], target[128];
    snprintf(path, sizeof(path), "/proc/self/fd/%s%d", prefix, fd);
    char *const args[] = { path, NULL };
    int opened = syscall(SYS_openat, AT_FDCWD, path, O_RDONLY, 0);
    if (opened >= 0)
        close(opened);
    if (opened != -1 || errno != ENOENT ||
        syscall(SYS_readlinkat, AT_FDCWD, path, target, sizeof(target)) != -1 || errno != ENOENT ||
        syscall(SYS_fchmodat, AT_FDCWD, path, 0700) != -1 || errno != ENOENT ||
        syscall(SYS_execve, path, args, NULL) != -1 || errno != ENOENT) {
        printf("FAIL: %s must be absent (open=%d errno=%d)\n", path, opened, errno);
        return 0;
    }
    printf("PASS: %s -> ENOENT\n", path);
    return 1;
}

static int check_dev_fd_link(int fd)
{
    char path[64];
    snprintf(path, sizeof(path), "/dev/fd/%d", fd);
    int reopened = syscall(SYS_openat, AT_FDCWD, path, O_RDONLY, 0);
    struct stat original, alias;
    int ok = reopened >= 0 && !syscall(SYS_fchmodat, AT_FDCWD, path, 0710) &&
             !fstat(fd, &original) && !fstat(reopened, &alias) &&
             original.st_dev == alias.st_dev && original.st_ino == alias.st_ino &&
             (original.st_mode & 0777) == 0710;
    if (reopened >= 0)
        close(reopened);
    printf("%s: real %s reopens and updates the unlinked inode\n", ok ? "PASS" : "FAIL", path);
    return ok;
}

static int check_ordinary_fd_directory(int fd)
{
    char root[] = "/tmp/fd-root-XXXXXX";
    char path[64], local[128];
    struct stat before, after;
    snprintf(path, sizeof(path), "/dev/fd/%d", fd);
    if (fstat(fd, &before) || !mkdtemp(root))
        return 0;
    pid_t pid = fork();
    if (pid == 0) {
        if (syscall(SYS_chroot, root) || chdir("/") || mkdir("/dev", 0700) ||
            mkdir("/dev/fd", 0700))
            _exit(1);
        /* Create via a relative name so absolute-path handling cannot mask a chmod bug. */
        int dir = open("/dev/fd", O_RDONLY | O_DIRECTORY);
        int named = syscall(SYS_openat, dir, strrchr(path, '/') + 1,
                            O_CREAT | O_EXCL | O_WRONLY, 0600);
        if (named < 0)
            _exit(2);
        int reopened = syscall(SYS_openat, AT_FDCWD, path, O_RDONLY, 0);
        struct stat expected, actual;
        int changed = syscall(SYS_fchmodat, AT_FDCWD, path, 0711);
        if (changed || fstat(named, &expected) || (expected.st_mode & 0777) != 0711)
            _exit(3);
        if (reopened < 0 || fstat(reopened, &actual) ||
            actual.st_dev != expected.st_dev || actual.st_ino != expected.st_ino)
            _exit(4);
        _exit(0);
    }
    int status = -1;
    int ok = pid > 0 && waitpid(pid, &status, 0) == pid &&
             WIFEXITED(status) && WEXITSTATUS(status) == 0 &&
             !fstat(fd, &after) && before.st_mode == after.st_mode;
    if (!ok)
        printf("FAIL: chroot child wait status=%d\n", status);
    snprintf(local, sizeof(local), "%s%s", root, path);
    unlink(local);
    snprintf(local, sizeof(local), "%s/dev/fd", root);
    rmdir(local);
    snprintf(local, sizeof(local), "%s/dev", root);
    rmdir(local);
    rmdir(root);
    printf("%s: ordinary %s changes only the named file\n", ok ? "PASS" : "FAIL", path);
    return ok;
}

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
    ok &= check_noncanonical(fd, "+");
    ok &= check_noncanonical(fd, "0");
    snprintf(link, sizeof(link), "/proc/self/fd/%d", fd);
    struct stat st;
    if (unlink(file) || syscall(SYS_fchmodat, AT_FDCWD, link, 0750) ||
        fstat(fd, &st) || (st.st_mode & 07777) != 0750) {
        perror("FAIL: chmod through an unlinked O_PATH fd");
        ok = 0;
    } else {
        puts("PASS: proc fd chmod updates the original inode");
    }
    ok &= check_dev_fd_link(fd);
    ok &= check_ordinary_fd_directory(fd);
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

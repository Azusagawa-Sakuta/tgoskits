/* Regression for the openat2 contract used by Nix NAR restoration. */
#define _GNU_SOURCE

#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <unistd.h>

#define RESOLVE_NO_XDEV 0x01
#define RESOLVE_NO_SYMLINKS 0x04
#define RESOLVE_BENEATH 0x08

#ifndef SYS_openat2
#if defined(__x86_64__) || defined(__aarch64__) || defined(__riscv) ||         \
    defined(__loongarch64)
#define SYS_openat2 437
#else
#error "SYS_openat2 is unknown for this architecture"
#endif
#endif

struct open_how {
    uint64_t flags;
    uint64_t mode;
    uint64_t resolve;
};

static int failures;

#define CHECK(condition, message)                                            \
    do {                                                                     \
        if (condition) {                                                     \
            printf("PASS: %s\n", message);                                  \
        } else {                                                             \
            printf("FAIL: %s: errno=%d (%s)\n", message, errno,              \
                   strerror(errno));                                         \
            failures++;                                                      \
        }                                                                    \
    } while (0)

static int openat2_beneath_no_symlinks(int dirfd, const char *path,
                                       uint64_t flags, uint64_t mode)
{
    const struct open_how how = {
        .flags = flags,
        .mode = mode,
        .resolve = RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS,
    };

    return (int)syscall(SYS_openat2, dirfd, path, &how, sizeof(how));
}

struct opened_file {
    dev_t device;
    ino_t inode;
    int error;
};

static struct opened_file shared_create(int dirfd)
{
    int fd = openat2_beneath_no_symlinks(dirfd, "shared", O_CREAT | O_WRONLY, 0600);
    if (fd < 0)
        return (struct opened_file){ .error = errno };
    struct stat st;
    struct opened_file result = {0};
    if (fstat(fd, &st)) {
        result.error = errno;
    } else {
        result.device = st.st_dev;
        result.inode = st.st_ino;
    }
    close(fd);
    return result;
}

static void check_concurrent_create(int dirfd)
{
    enum { rounds = 12 };
    int start[2], reply[2];
    if (pipe(start)) {
        CHECK(0, "create start gate");
        return;
    }
    if (pipe(reply)) {
        CHECK(0, "create result pipe");
        close(start[0]);
        close(start[1]);
        return;
    }
    pid_t pid = fork();
    if (pid == 0) {
        close(start[1]);
        close(reply[0]);
        for (int i = 0; i < rounds; ++i) {
            char byte;
            if (write(reply[1], "r", 1) != 1 || read(start[0], &byte, 1) != 1)
                _exit(1);
            struct opened_file child = shared_create(dirfd);
            if (write(reply[1], &child, sizeof(child)) != (ssize_t)sizeof(child))
                _exit(1);
        }
        _exit(0);
    }
    close(start[0]);
    close(reply[1]);
    CHECK(pid > 0, "fork a second creator");
    if (pid > 0) {
        int i;
        for (i = 0; i < rounds; ++i) {
            char ready;
            if (read(reply[0], &ready, 1) != 1 || write(start[1], "x", 1) != 1)
                break;
            struct opened_file parent = shared_create(dirfd), child;
            if (read(reply[0], &child, sizeof(child)) != (ssize_t)sizeof(child))
                break;
            struct stat named;
            if (parent.error || child.error || fstatat(dirfd, "shared", &named, 0) ||
                parent.device != child.device || parent.inode != child.inode ||
                parent.device != named.st_dev || parent.inode != named.st_ino) {
                printf("FAIL: O_CREAT round %d: parent errno=%d child errno=%d\n",
                       i + 1, parent.error, child.error);
                break;
            }
            if (i + 1 < rounds && unlinkat(dirfd, "shared", 0))
                break;
        }
        close(start[1]);
        int status;
        CHECK(waitpid(pid, &status, 0) == pid && WIFEXITED(status) &&
                  WEXITSTATUS(status) == 0 && i == rounds,
              "both O_CREAT callers open the named inode in all 12 rounds");
        int fd = openat2_beneath_no_symlinks(dirfd, "shared", O_CREAT | O_EXCL | O_WRONLY, 0600);
        CHECK(fd == -1 && errno == EEXIST, "O_EXCL rejects the existing regular file");
        if (fd >= 0)
            close(fd);
        unlinkat(dirfd, "shared", 0);
    } else {
        close(start[1]);
    }
    close(reply[0]);
}

static void check_mount_boundaries(void)
{
    const struct open_how how = { .flags = O_PATH | O_DIRECTORY, .resolve = RESOLVE_NO_XDEV };
    int proc = open("/proc", O_RDONLY | O_DIRECTORY);
    int saved = open(".", O_RDONLY | O_DIRECTORY);
    CHECK(proc >= 0 && saved >= 0 && !fchdir(proc), "place both cwd and dirfd on procfs");
    if (proc >= 0 && saved >= 0) {
        int fd = syscall(SYS_openat2, proc, "/", &how, sizeof(how));
        struct stat opened, root;
        CHECK(fd >= 0 && !fstat(fd, &opened) && !stat("/", &root) &&
                  opened.st_dev == root.st_dev && opened.st_ino == root.st_ino,
              "NO_XDEV starts an absolute path at the process root");
        if (fd >= 0)
            close(fd);
        CHECK(syscall(SYS_openat2, proc, "..", &how, sizeof(how)) == -1 && errno == EXDEV,
              "NO_XDEV rejects leaving procfs through a relative parent");
        CHECK(!fchdir(saved), "restore cwd");
    }
    if (saved >= 0)
        close(saved);
    if (proc >= 0)
        close(proc);
}

int main(void)
{
    const char *root = "/tmp/nix-openat2-resolve";
    char created[128];
    char link_path[128];

    snprintf(created, sizeof(created), "%s/sub/config.guess", root);
    snprintf(link_path, sizeof(link_path), "%s/link", root);
    unlink(created);
    unlink(link_path);
    rmdir("/tmp/nix-openat2-resolve/sub");
    rmdir(root);

    CHECK(mkdir(root, 0700) == 0, "create fixture root");
    CHECK(mkdir("/tmp/nix-openat2-resolve/sub", 0700) == 0,
          "create fixture subdirectory");

    int rootfd = open(root, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    CHECK(rootfd >= 0, "open fixture root directory");
    if (rootfd < 0)
        return 1;

    check_concurrent_create(rootfd);
    check_mount_boundaries();

    int filesystem_rootfd = open("/", O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    CHECK(filesystem_rootfd >= 0, "open filesystem root directory");
    if (filesystem_rootfd >= 0) {
        int dotfd = openat2_beneath_no_symlinks(
            filesystem_rootfd, ".", O_RDONLY | O_DIRECTORY | O_CLOEXEC, 0);
        CHECK(dotfd >= 0, "RESOLVE_BENEATH opens root directory dot path");
        if (dotfd >= 0)
            close(dotfd);
        close(filesystem_rootfd);
    }

    int fd = openat2_beneath_no_symlinks(
        rootfd, "sub/config.guess", O_CREAT | O_EXCL | O_WRONLY | O_CLOEXEC,
        0666);
    CHECK(fd >= 0,
          "Nix openat2 RESOLVE_BENEATH|RESOLVE_NO_SYMLINKS file creation");
    if (fd >= 0) {
        CHECK(write(fd, "nix\n", 4) == 4, "write restored NAR file");
        close(fd);
    }

    errno = 0;
    fd = openat2_beneath_no_symlinks(
        rootfd, "../nix-openat2-escape",
        O_CREAT | O_EXCL | O_WRONLY | O_CLOEXEC, 0666);
    CHECK(fd == -1 && errno == EXDEV,
          "RESOLVE_BENEATH rejects parent escape");
    if (fd >= 0) {
        close(fd);
        unlink("/tmp/nix-openat2-escape");
    }

    CHECK(symlink("sub", link_path) == 0, "create fixture symlink");
    struct open_how how = {
        .flags = O_PATH | O_CLOEXEC | O_NOFOLLOW | O_DIRECTORY,
        .resolve = RESOLVE_BENEATH,
    };
    int dir = syscall(SYS_openat2, rootfd, "sub", &how, sizeof(how));
    CHECK(dir >= 0, "tar opens a directory beneath its extraction root");
    if (dir >= 0) {
        CHECK(!mkdirat(dir, "inner", 0700), "mkdirat uses the O_PATH directory");
        unlinkat(dir, "inner", AT_REMOVEDIR);
        close(dir);
    }
    how.flags = O_RDONLY;
    fd = syscall(SYS_openat2, rootfd, "link/../sub/config.guess", &how, sizeof(how));
    CHECK(fd >= 0, "a relative link and an internal parent traversal stay beneath dirfd");
    if (fd >= 0)
        close(fd);
    CHECK(!symlinkat("../", rootfd, "escape"), "create escaping symlink");
    CHECK(syscall(SYS_openat2, rootfd, "escape", &how, sizeof(how)) < 0 && errno == EXDEV,
          "relative symlink cannot leave dirfd");
    unlinkat(rootfd, "escape", 0);
    CHECK(!symlinkat("/sub", rootfd, "absolute"), "create absolute symlink");
    CHECK(syscall(SYS_openat2, rootfd, "absolute", &how, sizeof(how)) < 0 && errno == EXDEV,
          "absolute symlink is rejected beneath dirfd");
    how.resolve = 0x10; /* RESOLVE_IN_ROOT */
    fd = syscall(SYS_openat2, rootfd, "/../absolute/config.guess", &how, sizeof(how));
    CHECK(fd >= 0, "absolute paths and links are relative to the temporary root");
    if (fd >= 0)
        close(fd);
    unlinkat(rootfd, "absolute", 0);
    how.resolve = RESOLVE_NO_XDEV;
    CHECK(syscall(SYS_openat2, AT_FDCWD, "/proc/self", &how, sizeof(how)) < 0 && errno == EXDEV,
          "mount crossing fails even before following a link");

    errno = 0;
    fd = openat2_beneath_no_symlinks(
        rootfd, "link/via-symlink", O_CREAT | O_EXCL | O_WRONLY | O_CLOEXEC,
        0666);
    CHECK(fd == -1 && errno == ELOOP,
          "RESOLVE_NO_SYMLINKS rejects an intermediate symlink");
    if (fd >= 0) {
        close(fd);
        unlink("/tmp/nix-openat2-resolve/sub/via-symlink");
    }

    errno = 0;
    fd = openat2_beneath_no_symlinks(rootfd, "link", O_RDONLY | O_CLOEXEC, 0);
    CHECK(fd == -1 && errno == ELOOP,
          "RESOLVE_NO_SYMLINKS rejects a final symlink");
    if (fd >= 0)
        close(fd);

    errno = 0;
    fd = openat2_beneath_no_symlinks(
        rootfd, "link", O_CREAT | O_EXCL | O_WRONLY | O_CLOEXEC, 0666);
    CHECK(fd == -1 && errno == EEXIST,
          "O_EXCL rejects an existing link without following it");
    if (fd >= 0)
        close(fd);

    close(rootfd);
    unlink(created);
    unlink(link_path);
    rmdir("/tmp/nix-openat2-resolve/sub");
    rmdir(root);

    if (failures != 0) {
        printf("NIX_OPENAT2_RESOLVE_FAILED: %d failure(s)\n", failures);
        return 1;
    }
    puts("NIX_OPENAT2_RESOLVE_PASSED");
    return 0;
}

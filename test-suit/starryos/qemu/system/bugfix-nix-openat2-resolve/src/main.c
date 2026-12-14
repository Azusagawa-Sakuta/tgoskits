/* Regression for the openat2 contract used by Nix NAR restoration. */
#define _GNU_SOURCE

#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <unistd.h>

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
    how.resolve = 0x01; /* RESOLVE_NO_XDEV */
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

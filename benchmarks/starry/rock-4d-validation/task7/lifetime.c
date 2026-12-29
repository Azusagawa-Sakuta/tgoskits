/* On a dedicated device hold all but one GEM slot, then observe the actual
 * global charge while a child owns the last slot and after it exits. */
#include <signal.h>
#include <sys/wait.h>
#include "gem.h"

enum { PAGE_BYTES = 4096, PER_OPEN = 1024, OWNERS = 4 };

static void send_byte(int fd)
{
    if (write(fd, "x", 1) != 1)
        die("pipe write");
}

static void receive_byte(int fd)
{
    char byte;
    if (read(fd, &byte, 1) != 1)
        die("pipe read");
}

static void expect_full(int probe)
{
    struct gem_create gem = {.size = PAGE_BYTES};
    if (ioctl(probe, CREATE, &gem) != -1 || errno != ENOMEM) {
        fprintf(stderr, "expected global GEM quota exhaustion, errno=%d\n", errno);
        exit(1);
    }
}

enum scenario { NORMAL, KILLED, DUPLICATED };

static void exercise(enum scenario which, const char *name)
{
    int ready[2], proceed[2];
    if (pipe(ready) || pipe(proceed))
        die("pipe");
    pid_t pid = fork();
    if (pid < 0)
        die("fork");
    if (!pid) {
        checked_close(ready[0]);
        checked_close(proceed[1]);
        int fd = card();
        allocate(fd, PAGE_BYTES);
        int last = -1;
        if (which == DUPLICATED) {
            last = dup(fd);
            if (last < 0)
                die("dup");
            checked_close(fd);
        }
        send_byte(ready[1]);
        receive_byte(proceed[0]);
        if (which == DUPLICATED) {
            checked_close(last);
            send_byte(ready[1]);
            receive_byte(proceed[0]); /* parent checks before process exit */
        }
        _exit(0); /* NORMAL deliberately leaves the open file to the kernel */
    }

    checked_close(ready[1]);
    checked_close(proceed[0]);
    receive_byte(ready[0]);
    int probe = card();
    expect_full(probe);
    if (which == KILLED) {
        if (kill(pid, SIGKILL))
            die("SIGKILL");
    } else {
        send_byte(proceed[1]);
    }
    if (which == DUPLICATED) {
        receive_byte(ready[0]);
        allocate(probe, PAGE_BYTES);
        send_byte(proceed[1]);
    }
    int status;
    if (waitpid(pid, &status, 0) != pid)
        die("waitpid");
    if (which == KILLED ? !WIFSIGNALED(status) || WTERMSIG(status) != SIGKILL
                        : !WIFEXITED(status) || WEXITSTATUS(status) != 0) {
        fprintf(stderr, "%s unexpected child status %d\n", name, status);
        exit(1);
    }
    if (which != DUPLICATED)
        allocate(probe, PAGE_BYTES);
    expect_full(probe);
    checked_close(probe);
    checked_close(ready[0]);
    checked_close(proceed[1]);
    printf("RECLAIM %s pid=%d slots=1\n", name, pid);
}

int main(void)
{
    setvbuf(stdout, NULL, _IONBF, 0);
    int holders[OWNERS];
    for (int i = 0; i < OWNERS; i++) {
        holders[i] = card();
        for (int j = 0; j < PER_OPEN - (i == 0); j++)
            allocate(holders[i], PAGE_BYTES);
    }
    exercise(NORMAL, "exit");
    exercise(KILLED, "sigkill");
    exercise(DUPLICATED, "last_fd");
    for (int i = 0; i < OWNERS; i++)
        checked_close(holders[i]);
    return 0;
}

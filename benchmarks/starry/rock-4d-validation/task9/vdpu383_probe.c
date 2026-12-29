#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>

#define MPP_IOC_CFG_V1 0x40047601U

#define MPP_CMD_PROBE_HW_SUPPORT 0x000U
#define MPP_CMD_QUERY_HW_ID 0x001U
#define MPP_CMD_QUERY_CMD_SUPPORT 0x002U
#define MPP_CMD_INIT_CLIENT_TYPE 0x100U
#define MPP_CMD_POLL_HW_FINISH 0x300U
#define MPP_CMD_RESET_SESSION 0x400U

#define VPU_CLIENT_RKVDEC 9U
#define HW_SUPPORT_RKVDEC (1U << VPU_CLIENT_RKVDEC)

struct mpp_req_v1 {
    uint32_t cmd;
    uint32_t flag;
    uint32_t size;
    uint32_t offset;
    uint64_t data_ptr;
};

static int mpp_cmd(int fd, uint32_t cmd, uint32_t size, void *data)
{
    struct mpp_req_v1 req;
    memset(&req, 0, sizeof(req));
    req.cmd = cmd;
    req.size = size;
    req.data_ptr = (uint64_t)(uintptr_t)data;
    return ioctl(fd, MPP_IOC_CFG_V1, &req);
}

static int check_proc_vdpu383(void)
{
    FILE *fp = fopen("/proc/vdpu383", "r");
    if (!fp) {
        perror("fopen /proc/vdpu383");
        return -1;
    }
    char buf[512];
    size_t n = fread(buf, 1, sizeof(buf) - 1, fp);
    fclose(fp);
    buf[n] = '\0';
    printf("/proc/vdpu383:\n%s", buf);

    if (!strstr(buf, "available: true")) {
        fprintf(stderr, "unexpected /proc/vdpu383: available != true\n");
        return -1;
    }
    if (!strstr(buf, "faulted: false")) {
        fprintf(stderr, "unexpected /proc/vdpu383: faulted != false\n");
        return -1;
    }
    return 0;
}

int main(void)
{
    if (check_proc_vdpu383() != 0)
        return 1;

    int probe_fd = open("/dev/mpp_service", O_RDWR | O_CLOEXEC);
    if (probe_fd < 0) {
        perror("open /dev/mpp_service");
        return 1;
    }

    uint32_t hw_support = 0;
    if (mpp_cmd(probe_fd, MPP_CMD_PROBE_HW_SUPPORT, sizeof(hw_support), &hw_support) != 0) {
        perror("PROBE_HW_SUPPORT");
        close(probe_fd);
        return 1;
    }
    printf("hw_support=0x%08x\n", hw_support);
    if ((hw_support & HW_SUPPORT_RKVDEC) == 0) {
        fprintf(stderr, "RKVDEC bit missing in hw_support\n");
        close(probe_fd);
        return 1;
    }

    uint32_t cmd_support = 0xdeadbeefU;
    if (mpp_cmd(probe_fd, MPP_CMD_QUERY_CMD_SUPPORT, sizeof(cmd_support), &cmd_support) != 0 ||
        cmd_support != 0) {
        fprintf(stderr, "QUERY_CMD_SUPPORT unexpected: ret/val=%u\n", cmd_support);
        close(probe_fd);
        return 1;
    }
    close(probe_fd);

    /* Repeatedly create and destroy RKVDEC sessions cleanly. */
    for (int i = 0; i < 8; i++) {
        int fd = open("/dev/mpp_service", O_RDWR | O_CLOEXEC);
        if (fd < 0) {
            perror("open /dev/mpp_service in loop");
            return 1;
        }
        uint32_t client = VPU_CLIENT_RKVDEC;
        if (mpp_cmd(fd, MPP_CMD_INIT_CLIENT_TYPE, sizeof(client), &client) != 0) {
            perror("INIT_CLIENT_TYPE");
            close(fd);
            return 1;
        }
        uint32_t hw_id = 0;
        if (mpp_cmd(fd, MPP_CMD_QUERY_HW_ID, sizeof(hw_id), &hw_id) != 0 || hw_id == 0 ||
            hw_id == 0xffffffffU) {
            fprintf(stderr, "QUERY_HW_ID failed at iter %d: hw_id=0x%08x\n", i, hw_id);
            close(fd);
            return 1;
        }
        if (i == 0)
            printf("rkvdec hw_id=0x%08x\n", hw_id);

        /* Poll with no staged registers must fail with EINVAL rather than hang. */
        errno = 0;
        if (mpp_cmd(fd, MPP_CMD_POLL_HW_FINISH, 0, NULL) == 0 || errno != EINVAL) {
            fprintf(stderr, "empty POLL expected EINVAL, got errno=%d\n", errno);
            close(fd);
            return 1;
        }
        if (mpp_cmd(fd, MPP_CMD_RESET_SESSION, 0, NULL) != 0) {
            perror("RESET_SESSION");
            close(fd);
            return 1;
        }
        close(fd);
    }

    printf("vdpu383_probe: all capability and session lifecycle checks passed\n");
    return 0;
}

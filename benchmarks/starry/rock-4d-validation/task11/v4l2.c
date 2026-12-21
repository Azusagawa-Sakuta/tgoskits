/* Read a real MJPEG frame through Linux's uvcvideo and V4L2 mmap path. */
#include <errno.h>
#include <fcntl.h>
#include <linux/videodev2.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <unistd.h>
#include "jpeg_check.h"

static void fail(const char *s) { perror(s); exit(1); }
#define CALL(x,v) do { if (ioctl(fd,x,&(v))<0) fail(#x); } while(0)
int main(int argc,char **argv) {
    if (argc!=3) return 2;
    setbuf(stdout,NULL);
    alarm(15);
    int fd=open(argv[1],O_RDWR|O_NONBLOCK);
    if (fd<0) fail("open");
    struct v4l2_capability cap={0};
    CALL(VIDIOC_QUERYCAP,cap);
    printf("device=%s driver=%s card=%s bus=%s\n",argv[1],cap.driver,cap.card,cap.bus_info);
    if (!(cap.device_caps & V4L2_CAP_VIDEO_CAPTURE)) return 3;
    enum v4l2_buf_type type=V4L2_BUF_TYPE_VIDEO_CAPTURE;
    struct v4l2_format fmt={.type=type};
    fmt.fmt.pix.width=640;
    fmt.fmt.pix.height=480;
    fmt.fmt.pix.pixelformat=V4L2_PIX_FMT_MJPEG;
    fmt.fmt.pix.field=V4L2_FIELD_ANY;
    CALL(VIDIOC_S_FMT,fmt);
    if (fmt.fmt.pix.width!=640 || fmt.fmt.pix.height!=480 || fmt.fmt.pix.pixelformat!=V4L2_PIX_FMT_MJPEG) return 4;
    struct v4l2_streamparm p={.type=type};
    p.parm.capture.timeperframe=(struct v4l2_fract){1,30};
    CALL(VIDIOC_S_PARM,p);
    printf("format=MJPEG size=%ux%u interval=%u/%u\n",fmt.fmt.pix.width,fmt.fmt.pix.height,
           p.parm.capture.timeperframe.numerator,p.parm.capture.timeperframe.denominator);
    struct v4l2_requestbuffers req={.type=type,.memory=V4L2_MEMORY_MMAP,.count=4};
    CALL(VIDIOC_REQBUFS,req);
    if (!req.count || req.count>16) return 5;
    unsigned char *map[16]={0};
    size_t lengths[16]={0};
    for (unsigned i=0;i<req.count;++i) {
        struct v4l2_buffer b={.type=type,.memory=req.memory,.index=i};
        CALL(VIDIOC_QUERYBUF,b);
        map[i]=mmap(NULL,b.length,PROT_READ|PROT_WRITE,MAP_SHARED,fd,b.m.offset);
        if (map[i]==MAP_FAILED) fail("mmap");
        lengths[i]=b.length;
        CALL(VIDIOC_QBUF,b);
    }
    CALL(VIDIOC_STREAMON,type);
    int saved=0;
    struct pollfd pollfd={.fd=fd,.events=POLLIN};
    for (unsigned count=0;!saved && count<45;++count) {
        int rc=poll(&pollfd,1,4500);
        if (!rc) { puts("frame timeout"); break; }
        if (rc<0) fail("poll");
        struct v4l2_buffer b={.type=type,.memory=req.memory};
        CALL(VIDIOC_DQBUF,b);
        if (b.index>=req.count || b.bytesused>lengths[b.index]) return 6;
        const unsigned char *data=map[b.index];
        size_t n=b.bytesused;
        printf("sequence=%u bytes=%zu error=%d\n",b.sequence,n,!!(b.flags & V4L2_BUF_FLAG_ERROR));
        while (n>3 && (data[n-2]!=255 || data[n-1]!=217)) --n;
        if (!(b.flags & V4L2_BUF_FLAG_ERROR)) {
            if (!valid_mjpeg(data, n, 640, 480)) {
                fprintf(stderr, "invalid JPEG or dimensions, sequence=%u\n", b.sequence);
                break;
            }
            FILE *f=fopen(argv[2],"wbx");
            if (!f) fail("open output");
            if (fwrite(data,1,n,f)!=n || fclose(f)) fail("write output");
            saved=1;
        } else { CALL(VIDIOC_QBUF,b); }
    }
    CALL(VIDIOC_STREAMOFF,type);
    for (unsigned i=0;i<req.count;++i) munmap(map[i],lengths[i]);
    close(fd);
    if (!saved) return 7;
    puts("LINUX_UVC_FRAME_OK");
    return 0;
}

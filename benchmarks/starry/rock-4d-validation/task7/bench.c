#define _GNU_SOURCE
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
#include <unistd.h>
#include <stdarg.h>
#include <stdatomic.h>
#include <fcntl.h>
#include <time.h>
#include <sys/syscall.h>
#include <sys/ioctl.h>
#include <dlfcn.h>
#include "rknn_api.h"
#define DEMO "/opt/rk3576-npu-demo/"
#define LOG_MAX 100000
typedef unsigned long long U;
static U now(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC,&t)) abort();
    return (U)t.tv_sec*1000000000ull+(U)t.tv_nsec;
}
static void nap(long nanos) {
    struct timespec t={.tv_nsec=nanos};
    nanosleep(&t,NULL);
}
static struct event {U start,end; unsigned req,mask; int status,err,iter; } events[LOG_MAX];
static atomic_uint pos;
static atomic_int iter=-3;
static int retry_mode;
static FILE *trace;
static void dump(void) {
    if (!trace) return;
    unsigned n=atomic_load(&pos);
    fprintf(trace,"start,end,cmd,mask,rc,err,iter\n");
    for (unsigned i=0; i<n&&i<LOG_MAX; ++i) {
        struct event *e=&events[i];
        fprintf(trace,"%llu,%llu,%x,%u,%d,%d,%d\n",e->start,e->end,e->req,e->mask,e->status,e->err,e->iter);
    }
    fclose(trace);
    if (n>=LOG_MAX) fprintf(stderr,"TRACE_OVERFLOW\n");
}
/* Observe only ioctls from this test process. Preserve every kernel result,
   including collisions during explicit bounded retry trials. */
int ioctl(int fd,unsigned long req,...) {
    va_list ap;
    va_start(ap,req);
    void *arg=va_arg(ap,void *);
    va_end(ap);
    unsigned nr=_IOC_NR(req), m=0;
    int vendor=(_IOC_TYPE(req)=='d' && nr>=0x40 && nr<=0x45);
    if (vendor && nr==0x41 && _IOC_SIZE(req)>=60 && arg)
        memcpy(&m,(unsigned char *)arg+56,sizeof(m));
    U deadline=now()+3000000000ull;
    for (;;) {
        U s=now();
        int r=(int)syscall(SYS_ioctl,fd,req,arg);
        int err=errno;
        U end=now();
        unsigned idx=atomic_fetch_add(&pos,1);
        if (idx<LOG_MAX)
            events[idx]=(struct event){s,end,(unsigned)req,m,r,r<0?err:0,atomic_load(&iter)};
        if (r>=0 || !retry_mode || !vendor || (err!=EEXIST && err!=EBUSY) || end>=deadline) {
            errno=err;
            return r;
        }
        nap(250000);
    }
}
static void signalfile(const char *path) {
    FILE *f=fopen(path,"wb");
    if (!f) {perror(path); exit(12);}
    fputs("1",f); fclose(f);
}
static void awaitfile(const char *path) {
    U limit=now()+90000000000ull;
    while (access(path,F_OK)) {
        if(now()>limit){fprintf(stderr,"WAIT_TIMEOUT %s\n",path);exit(13);}
        nap(1000000);
    }
}
static unsigned char *read_all(const char *p, size_t *n) {
    FILE *f=fopen(p,"rb");
    if(!f){perror(p);exit(14);}
    fseek(f,0,SEEK_END);
    long sz=ftell(f);
    if(sz<=0 || sz>100000000)exit(15);
    rewind(f);
    unsigned char *b=malloc(sz);
    if(!b || fread(b,1,sz,f)!=(size_t)sz)exit(16);
    fclose(f);
    *n=sz;
    return b;
}
#define SYM(fn) __typeof__(&rknn_##fn) fn=dlsym(lib,"rknn_"#fn); if(!fn){puts(dlerror());return 4;}
#define RUN(x) do { int rc=(x); if(rc){fprintf(stderr,"FAIL %s rc=%d err=%d iter=%d\n",#x,rc,errno,atomic_load(&iter)); fail=1;goto done;} } while(0)
static int number(const char *s) {
    int x=0;
    if (!*s) exit(8);
    while(*s){if (*s<'0'||*s>'9'||x>4000) exit(8); x=x*10+*s++-'0';}
    return x;
}
int main(int argc,char **v) {
    if(argc!=8) {fprintf(stderr,"bench A|B mask count tag peer|- retry write_ref\n");return 1;}
    int a=v[1][0]=='A', mask=number(v[2]), n=number(v[3]), pair=strcmp(v[5],"-")!=0;
    retry_mode=number(v[6]);
    int create=number(v[7]);
    if (mask<0 || mask>3 || n<=0 || n>4000) return 1;
    setvbuf(stdout,NULL,_IONBF,0);
    char path[144],ready[144],peer[144],finished[144],other_finished[144];
    snprintf(path,sizeof path,"%s.csv",v[4]);
    snprintf(ready,sizeof ready,"%s.ready",v[4]); snprintf(peer,sizeof peer,"%s.ready",v[5]);
    snprintf(finished,sizeof finished,"%s.done",v[4]); snprintf(other_finished,sizeof other_finished,"%s.done",v[5]);
    trace=fopen(path,"wb"); if(!trace)return 1;
    atexit(dump);
    printf("META tag=%s pid=%d model=%s mask=%d n=%d retry=%d\n",v[4],getpid(),v[1],mask,n,retry_mode);
    void *lib=dlopen(DEMO "librknnrt.so",RTLD_NOW|RTLD_LOCAL);
    if(!lib){puts(dlerror());return 3;}
    SYM(init);SYM(query);SYM(set_core_mask);SYM(inputs_set);SYM(run);
    SYM(outputs_get);SYM(outputs_release);SYM(destroy);
    int fail=0, mismatch=0;
    rknn_context ctx=0;
    size_t size=0;
    unsigned char *model=read_all(a?DEMO "tennis-rk3576-heads-fp16.rknn":"mobile.rknn",&size);
    RUN(init(&ctx,model,size,0,NULL));
    int cm=set_core_mask(ctx,(rknn_core_mask)mask);
    printf("CORE mask=%d ret=%d\n",mask,cm);
    if(cm){fail=1;goto done;}
    rknn_sdk_version sdk={0};
    RUN(query(ctx,RKNN_QUERY_SDK_VERSION,&sdk,sizeof sdk));
    printf("VERSION runtime=%s driver=%s\n",sdk.api_version,sdk.drv_version);
    rknn_input_output_num io={0};
    RUN(query(ctx,RKNN_QUERY_IN_OUT_NUM,&io,sizeof io));
    if(io.n_input!=1 || io.n_output==0 || io.n_output>8){fail=1;goto done;}
    rknn_tensor_attr attr={0};
    RUN(query(ctx,RKNN_QUERY_INPUT_ATTR,&attr,sizeof attr));
    unsigned w=a?640:224;
    printf("SHAPE in=%u,%u,%u,%u fmt=%d out=%u\n",attr.dims[0],attr.dims[1],attr.dims[2],attr.dims[3],attr.fmt,io.n_output);
    if(attr.n_elems!=w*w*3){fail=1;goto done;}
    unsigned char *src=read_all(DEMO "input.ppm",&size);
    if(size!=640*640*3+15 || memcmp(src,"P6\n640 640\n255\n",15)){fprintf(stderr,"PPM size=%zu\n",size);fail=1;goto done;}
    unsigned char *rgb=malloc(w*w*3);
    for(unsigned y=0;y<w;++y)for(unsigned x=0;x<w;++x)
        memcpy(rgb+3*(y*w+x),src+15+3*((y*640/w)*640+(x*640/w)),3);
    rknn_input in={.index=0,.buf=rgb,.size=w*w*3,.type=RKNN_TENSOR_UINT8,.fmt=RKNN_TENSOR_NHWC};
    const char *refname=a?"A.ref":"B.ref";
    unsigned char *ref=NULL; size_t refsize=0;
    if(!create)ref=read_all(refname,&refsize);
    if(create){
        FILE *f=fopen(a?"A.rgb":"B.rgb","wb");
        if(!f || fwrite(rgb,1,w*w*3,f)!=w*w*3 || fclose(f))return 6;
    }
    for(int k=-2;k<n;k++){
        if (k==0 && pair) {
            signalfile(ready);awaitfile(peer);
        }
        atomic_store(&iter,k);
        rknn_output out[8]={0};
        for(unsigned j=0;j<io.n_output;++j)out[j].index=j;
        rknn_run_extend opt={.timeout_ms=10000};
        U start=now();
        RUN(inputs_set(ctx,1,&in));
        U run_start=now();
        RUN(run(ctx,&opt));
        U run_end=now();
        RUN(outputs_get(ctx,io.n_output,out,NULL));
        U end=now();
        size_t total=0;
        for(unsigned j=0;j<io.n_output;++j){
            if(!out[j].buf || !out[j].size) {fail=1;goto done;}
            total+=out[j].size;
        }
        if(!ref){
            ref=malloc(total);refsize=total;
            if(!ref)return 6;
            size_t off=0;
            for(unsigned j=0;j<io.n_output;++j){memcpy(ref+off,out[j].buf,out[j].size);off+=out[j].size;}
            FILE *f=fopen(refname,"wb");
            if(!f || fwrite(ref,1,total,f)!=total || fclose(f))return 6;
        }
        int same=total==refsize;size_t off=0;
        for(unsigned j=0;j<io.n_output&&same;++j) {
            if(memcmp(ref+off,out[j].buf,out[j].size))same=0;
            off+=out[j].size;
        }
        if(!same)mismatch++;
        RUN(outputs_release(ctx,io.n_output,out));
        printf("R %d %llu %llu %llu %llu %zu %d\n",k,start,run_start,run_end,end,total,same);
    }
done:
    atomic_store(&iter,-4);
    if(pair) {
        signalfile(ready);
        signalfile(finished);
        awaitfile(other_finished);
        if (!a)nap(50000000);
    }
    if(ctx && destroy(ctx))fail=1;
    printf("END fail=%d mismatch=%d events=%u\n",fail,mismatch,atomic_load(&pos));
    return fail||mismatch||atomic_load(&pos)>=LOG_MAX;
}

/* USB transport included only by drive.c. No standalone speed interface. */
#include "esp_cdc.h"
#include <stdlib.h>

static byte init_cmd[]={170,85,1,0,1}, config[]={170,85,2,4,0x12,0x48,0x00,0xc8,0x94};
static byte stop_cmd[]={170,85,0x11,1,2,0x12}, enc_cmd[]={170,85,0x22,0,0x22};
static byte reset_cmd[]={170,85,255,0,255}, drive[9]={170,85,0x13,4,0,0,0,0,0};
static struct endpoints ep;
static int fd=-1, used, armed, broken, target[2], moved;
static long long start, last, sent;
static struct sample { int state,r0,r1,c0,c1; long long time; } cur;
enum { LOW=24, MAX_RPM=50, MAX_BURST_MS=350 };

static byte check(const byte *p,int n) {
    byte v=0;
    for(int i=2;i<n;i++) v^=p[i];
    return v;
}
static int valid(const byte *p,int n) {
    return n>=5 && p[0]==170 && p[1]==85 && p[3]+5==n && !check(p,n);
}
static int speed_frame(int x,int y) {
    int regular=(x>=-LOW && x<=LOW && y>=-LOW && y<=LOW && (x || y));
    if(!regular) return -1;
    drive[4]=(uint16_t)x>>8; drive[5]=(byte)x;
    drive[6]=(uint16_t)y>>8; drive[7]=(byte)y;
    drive[8]=check(drive,8);
    return 0;
}
static int exchange(byte *tx,int len) {
    if(fd<0 || broken || !valid(tx,len)) return -1;
    int expect=tx==query ? 12 : (tx==enc_cmd ? 13 : 6);
    sent=now_ms();
    long long end=sent+85;
    if(transfer(fd,ep.tx,tx,len,end)!=len) goto fail;
    int n=0;
    while(n<expect && now_ms()<end) {
        int z=transfer(fd,ep.rx,response+n,64,end);
        if(z<0) goto fail;
        n+=z;
    }
    if(n!=expect || !valid(response,n)) goto fail;
    if(tx==query) {
        if(status(response,n)!=response || response[9] || response[10]) goto fail;
    } else if(tx==enc_cmd) {
        if(response[2]!=0x22) goto fail;
    } else {
        if(response[2]!=0x80 || response[4]!=tx[2]) goto fail;
        printf("ACK tx=%lld rx=%lld cmd=%02x",sent,now_ms(),tx[2]);
        if(tx==drive) printf(" speed=%d,%d",(int16_t)((tx[4]<<8)|tx[5]),(int16_t)((tx[6]<<8)|tx[7]));
        puts("");
    }
    return 0;
fail:
    fprintf(stderr,"FAIL exchange cmd=%02x time=%lld errno=%d\n",tx[2],now_ms(),errno);
    broken=1;
    return -1;
}
#define SEND(buf) exchange(buf,sizeof(buf))
static int32_t be32(const byte *p) {
    return (int32_t)((uint32_t)p[0]<<24 | (uint32_t)p[1]<<16 | (uint32_t)p[2]<<8 | p[3]);
}
static int snapshot(void) {
    if(SEND(query)) return -1;
    cur.time=now_ms();
    cur.state=response[4];
    cur.r0=(int16_t)((response[5]<<8)|response[6]);
    cur.r1=(int16_t)((response[7]<<8)|response[8]);
    if(SEND(enc_cmd)) return -1;
    cur.c0=be32(response+4); cur.c1=be32(response+8);
    printf("OBS t=%lld e=%lld dt=%lld state=%d rpm=%d,%d enc=%d,%d\n",
        cur.time,now_ms(),start ? cur.time-start : -1,cur.state,cur.r0,cur.r1,cur.c0,cur.c1);
    if(abs(cur.r0)>MAX_RPM || abs(cur.r1)>MAX_RPM) return -1;
    if(cur.state==3 && start) {
        if((target[0]==0 && cur.r0) || (target[1]==0 && cur.r1) ||
           target[0]*cur.r0<0 || target[1]*cur.r1<0) return -1;
        if(cur.r0) moved|=1;
        if(cur.r1) moved|=2;
    }
    return 0;
}
static void release_device(void) {
    if(fd>=0) close(fd);
    fd=-1;
}
static int connect_usb(void) {
    char path[PATH_MAX];
    if(lookup(path,sizeof path)!=1) return -1;
    fd=open(path,O_RDWR|O_CLOEXEC);
    if(fd<0 || claim_data(fd,&ep)) { release_device(); return -1; }
    broken=0;
    return 0;
}
/* Do not reuse an URB or endpoint after a failed transaction. */
static int halt(void) {
    if(armed) {
        armed=0;
        if(SEND(stop_cmd)) {
            release_device();
            if(!connect_usb()) (void)SEND(reset_cmd);
            return -1;
        }
    }
    return 0;
}
static int fail(void) {
    (void)halt(); release_device();
    fprintf(stderr,"ABORT time=%lld\n",now_ms());
    return -1;
}
static int still(int state) {
    return !snapshot() && cur.state==state && !cur.r0 && !cur.r1;
}
static int settled(void) {
    long long began=now_ms(), stable=0;
    int x=0,y=0;
    while(now_ms()-began<920) {
        if(snapshot() || cur.state) return -1;
        if(cur.r0 || cur.r1) stable=0;
        else if(!stable || cur.c0!=x || cur.c1!=y) {
            x=cur.c0; y=cur.c1; stable=now_ms();
        } else if(now_ms()-stable>=190) {
            printf("ZERO_REPORT since=%lld verified=%lld enc=%d,%d moved=%d\n",stable,now_ms(),x,y,moved);
            return 0;
        }
        usleep(30000);
    }
    return -1;
}
int wheel_open(void) {
    if(used || fd!=-1) return -1;
    used=1;
    setbuf(stdout,NULL);
    printf("pid=%ld connect=%lld freq=200 ppr_cfg=4680\n",(long)getpid(),now_ms());
    if(connect_usb() || !still(0)) return fail();
    int a=cur.c0,b=cur.c1;
    usleep(60000);
    if(!still(0) || cur.c0!=a || cur.c1!=b) return fail();
    return 0;
}
static int begin(int a,int b,long long deadline) {
    if(fd<0 || armed || start || speed_frame(a,b) || now_ms()>=deadline) return fail();
    target[0]=a; target[1]=b; armed=1;
    if(SEND(init_cmd) || !still(1) || SEND(config) || !still(2) ||
       cur.c0 || cur.c1 || now_ms()>=deadline || SEND(drive)) return fail();
    start=last=sent;
    return 0;
}
int wheel_stop(void) {
    if(fd<0 || halt() || settled()) return fail();
    release_device();
    return moved;
}
int wheel_halt_now(void) {
    if(fd<0 || halt()) return fail();
    return 0;
}

/* Retain the private transport helpers from the on-board build. They are
 * hidden by -fvisibility=hidden and have no CLI or ROS topic. */
int wheel_fire(int action, long long capture) {
    if(action<1 || action>3 || fd<0 || armed || start || capture>now_ms() ||
       now_ms()-capture>=210 || !still(0)) return fail();
    int left=action==2 ? 0 : -LOW;
    int right=action==3 ? 0 : -LOW;
    if(begin(left,right,capture+265)) return -1;
    return 0;
}
int wheel_sample(void) {
    if(!armed || !start) return -1;
    if(now_ms()-start>=MAX_BURST_MS) return halt() ? -1 : 1;
    if(snapshot() || cur.state!=3) return fail();
    return 0;
}

/* Stationary ESP32 USB watchdog test. Fixed transactions only.
 * First process enables READY with zero outputs then exits. Subsequent
 * processes can only request a zero-rpm snapshot. NO SPEED MESSAGES. */
#include "esp_cdc.h"

/* Same 4680 PPR and 20 kHz defaults as the verified USB sketch. */
static byte init_request[]={0xaa,0x55,0x01,0x00,0x01};
static byte cfg_request[]={0xaa,0x55,0x02,0x04,0x12,0x48,0x4e,0x20,0x32};
static byte disarm[]={0xaa,0x55,0xff,0x00,0xff};

static int valid(byte *p, int n) {
    if(n<5 || p[0]!=0xaa || p[1]!=0x55 || p[3]+5!=n) return 0;
    byte v=0;
    for(int i=2;i<n;i++) v^=p[i];
    return v==0;
}
static int exchange(int fd, struct endpoints e, byte *tx, int len, int state) {
    if(!valid(tx,len)) return 1;
    long long a=now_ms();
    if(transfer(fd,e.tx,tx,len,a+100)!=len) { perror("tx"); return 1; }
    // A ZLP can terminate the previous USB transfer. Consume empty
    // packets within a single deadline, never reuse a prior response.
    int n=0;
    while(n<(tx==query?12:6) && now_ms()<a+180) {
        int bytes=transfer(fd,e.rx,response+n,64,a+180);
        if(bytes<0) { perror("rx"); return 1; }
        n+=bytes;
    }
    printf("pid=%ld tx_ms=%lld code=%02x rx_ms=%lld rx=",(long)getpid(),a,tx[2],now_ms());
    for(int i=0;i<n;i++) printf("%02x",response[i]);
    if(!valid(response,n)) { puts(" invalid"); return 1; }
    if(tx==query) {
        if(n!=12 || status(response,n)!=response || memcmp(response+5,"\0\0\0\0\0\0",6)) {
            puts(" unexpected status"); return 1;
        }
        printf(" state=%u rpm=0,0\n",response[4]);
        return response[4]!=state;
    }
    puts("");
    return !(n==6 && response[2]==0x80 && response[4]==tx[2]);
}

int main(int argc, char **argv) {
    setbuf(stdout,NULL);
    if(argc!=2) return 2;
    if(!strcmp(argv[1],"--selftest")) {
        if(!valid(init_request,sizeof init_request) || !valid(cfg_request,sizeof cfg_request)
          || !valid(disarm,sizeof disarm) || !valid(query,sizeof query)) return 1;
        if(init_request[2]!=1 || cfg_request[2]!=2 || disarm[2]!=255 || query[2]!=33) return 1;
        puts("PASS fixed stationary frame set");
        return 0;
    }
    int start=!strcmp(argv[1],"--ready-exit");
    int observe=!strcmp(argv[1],"--check-ready");
    int drain=!strcmp(argv[1],"--drain");
    if(!start && !observe && !drain && strcmp(argv[1],"--check-uninit")) return 2;
    char path[PATH_MAX];
    if(lookup(path,sizeof path)!=1) return 3;
    int fd=open(path,O_RDWR|O_CLOEXEC);
    if(fd<0) return 4;
    struct endpoints e;
    int rc=claim_data(fd,&e);
    if(!rc && drain) {
        int count=0;
        while(count<8) {
            int n=transfer(fd,e.rx,response,64,now_ms()+70);
            if(n<0 && errno==ETIMEDOUT) { puts("RX idle"); break; }
            if(n<0) { perror("drain"); rc=6; break; }
            printf("unclaimed %d bytes: ",n);
            for(int i=0;i<n;i++) printf("%02x",response[i]);
            puts("");
            count++;
        }
        if(count==8) rc=7;
    } else if(!rc) rc=exchange(fd,e,query,sizeof query,observe ? 2:0);
    if(!rc && start) {
        rc=exchange(fd,e,init_request,sizeof init_request,0)
          || exchange(fd,e,query,sizeof query,1)
          || exchange(fd,e,cfg_request,sizeof cfg_request,0)
          || exchange(fd,e,query,sizeof query,2);
        if(rc) exchange(fd,e,disarm,sizeof disarm,0);
    }
    if(close(fd)<0) return 5;
    printf("pid=%ld closed_ms=%lld rc=%d\n",(long)getpid(),now_ms(),rc);
    return rc;
}

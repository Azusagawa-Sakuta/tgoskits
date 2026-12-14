/* Board half of a two-way UDP test. Run on the isolated direct Ethernet link. */
#include <arpa/inet.h>
#include <errno.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>
enum { COUNT=256, SIZE=1024 };
static void packet(unsigned char *buf, unsigned seq, unsigned dir) {
    uint32_t id=htonl(seq);
    memcpy(buf,&id,4);
    for (unsigned j=4;j<SIZE;j++) buf[j]=(j*13+seq*7+dir)&255;
}
int main(int argc,char **argv) {
    int fd=socket(AF_INET,SOCK_DGRAM,0);
    struct sockaddr_in local={.sin_family=AF_INET,.sin_port=htons(46379)};
    struct sockaddr_in peer={.sin_family=AF_INET,.sin_port=htons(46378)};
    if (argc!=3 || fd<0 || inet_pton(AF_INET,argv[1],&local.sin_addr)!=1 ||
        inet_pton(AF_INET,argv[2],&peer.sin_addr)!=1 ||
        bind(fd,(void*)&local,sizeof(local))<0 || connect(fd,(void*)&peer,sizeof(peer))<0) {
        perror("use udp-r4 BOARD_IP PC_IP");return 2;
    }
    struct pollfd pfd={.fd=fd,.events=POLLIN};
    unsigned char buf[SIZE+1],expected[SIZE],seen[COUNT]={0};
    unsigned rx=0,dup=0,bad=0,tx=0;
    printf("R4_UDP_READY\n");fflush(stdout);
    for (unsigned k=0;k<COUNT*2 && rx<COUNT;k++){
        if (poll(&pfd,1,rx?1500:5000)<=0) break;
        ssize_t n=recv(fd,buf,sizeof(buf),0);
        if(n!=SIZE){bad++;continue;}
        uint32_t id;
        memcpy(&id,buf,4);
        id=ntohl(id);
        packet(expected,id,17);
        if(id>=COUNT || memcmp(expected,buf,SIZE))bad++;
        else if(seen[id])dup++;
        else {seen[id]=1;rx++;}
    }
    for(unsigned k=0;k<COUNT;k++) {
        packet(buf,k,73);
        tx+=send(fd,buf,SIZE,0)==SIZE;
        usleep(3000);
    }
    printf("BOARD rx=%u tx=%u missing=%u dup=%u bad=%u\n",rx,tx,COUNT-rx,dup,bad);
    close(fd);
    return !(rx==COUNT && tx==COUNT && !bad && !dup);
}

/* Two forward-only commands. The entry points verify freshness and enforce the motion budget. */
#include "wheels.c"
#define API __attribute__((visibility("default")))
static long long cutoff,cap_used,last_stop;
API int follow_open(void) {return wheel_open();}
API int follow_clock(long long cap) {
    if(fd<0 || cutoff || cap<=0 || cap>now_ms() || now_ms()-cap>310) return fail();
    cutoff=cap+300000;
    return 0;
}
API int follow_send(int a,int b,long long cap,int initial) {
    long long t=now_ms();
    if(fd<0 || !cutoff || cap<=cap_used || cap>t || t-cap>=210 || t+60>=cutoff ||
       a<12 || b<12 || abs(a-b)>10) return fail();
    if(initial) {
        if(a!=24 || b!=24 || armed || start || t-last_stop<120 ||
           t+550>=cutoff || !still(0) || begin(-a,-b,cap+265)) return fail();
    } else {
        if(a>22 || b>22 || (abs(a-b)>4 && a!=22 && b!=22) || !armed || !start || t-last>=280 ||
           target[0]>=0 || target[1]>=0) return fail();
        if(t-last<25) return 1;
        if(snapshot() || cur.state!=3 || now_ms()-cap>242 || now_ms()-last>=300 ||
           now_ms()+30>=cutoff || speed_frame(-a,-b)) return fail();
        target[0]=-a; target[1]=-b;
        if(SEND(drive)) return fail();
        last=sent;
    }
    cap_used=cap;
    return 0;
}
API int follow_brake(void) {
    if(!armed || !start || wheel_halt_now() || snapshot() || cur.state!=0) return fail();
    start=last=0;
    last_stop=now_ms();
    return 0;
}
API int follow_close(void) {
    if(fd<0) return -1;
    return wheel_stop();
}

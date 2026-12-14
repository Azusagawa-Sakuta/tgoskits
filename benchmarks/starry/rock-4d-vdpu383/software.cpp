// Single-threaded OpenH264 reference. Emit tightly packed NV12 in display order.
#include <wels/codec_api.h>
#include <array>
#include <cstdio>
#include <cstdint>
#include <cstring>
#include <fstream>
#include <iterator>
#include <vector>
#include <time.h>
#include <sys/resource.h>

static long long ns(clockid_t id) {
    timespec t{};
    return clock_gettime(id,&t) == 0 ? (long long)t.tv_sec*1000000000+t.tv_nsec : -1;
}
static long long cpu_ns() {
    rusage r{};
    if(getrusage(RUSAGE_SELF,&r)) return -1;
    return (r.ru_utime.tv_sec+r.ru_stime.tv_sec)*1000000000LL+
           (r.ru_utime.tv_usec+r.ru_stime.tv_usec)*1000LL;
}
int main(int argc, char **argv) {
    if(argc!=3) { fprintf(stderr,"software clip.h264 sw.nv12\n");return 2; }
    std::ifstream in(argv[1],std::ios::binary);
    if(!in.good()) return 3;
    std::vector<unsigned char> src((std::istreambuf_iterator<char>(in)),{});
    std::vector<size_t> starts;
    const unsigned char marker[5]={0,0,0,1,0x67};
    for(size_t i=0;i+5<=src.size();++i)
        if(!memcmp(src.data()+i,marker,5)) starts.push_back(i);
    if(starts.size()!=12 || starts[0]) return 4;
    starts.push_back(src.size());
    ISVCDecoder *dec=nullptr;
    SDecodingParam param{};
    param.eEcActiveIdc=ERROR_CON_DISABLE;
    param.sVideoProperty.eVideoBsType=VIDEO_BITSTREAM_AVC;
    if(WelsCreateDecoder(&dec) || !dec || dec->Initialize(&param)) return 5;
    constexpr int w=320,h=192,n=w*h*3/2;
    std::vector<uint8_t> out(12*n);
    const auto cpu=cpu_ns(), proc=ns(CLOCK_PROCESS_CPUTIME_ID), begin=ns(CLOCK_MONOTONIC);
    if(begin<0) return 6;
    std::array<long long,12> times{};
    for(int i=0;i<12;i++){
        unsigned char *yuv[3]={};
        SBufferInfo info{};
        auto t=ns(CLOCK_MONOTONIC);
        auto status=dec->DecodeFrameNoDelay(src.data()+starts[i],int(starts[i+1]-starts[i]),yuv,&info);
        const auto &fmt=info.UsrData.sSystemBuffer;
        if(status!=dsErrorFree || info.iBufferStatus!=1 || fmt.iWidth!=w || fmt.iHeight!=h ||
           !yuv[0] || !yuv[1] || !yuv[2] || fmt.iStride[0]<w || fmt.iStride[1]<w/2) {
            fprintf(stderr,"bad frame %d status=%d ready=%d\n",i,status,info.iBufferStatus);
            return 7;
        }
        uint8_t *dst=out.data()+i*n;
        for(int j=0;j<h;j++) memcpy(dst+j*w,yuv[0]+fmt.iStride[0]*j,w);
        for(int j=0;j<h/2;j++) for(int k=0;k<w/2;k++) {
            dst[w*h+j*w+2*k]=yuv[1][fmt.iStride[1]*j+k];
            dst[w*h+j*w+2*k+1]=yuv[2][fmt.iStride[1]*j+k];
        }
        times[i]=ns(CLOCK_MONOTONIC)-t;
    }
    auto wall=ns(CLOCK_MONOTONIC)-begin;
    auto consumed=proc<0?-1:ns(CLOCK_PROCESS_CPUTIME_ID)-proc;
    auto used=cpu<0?-1:cpu_ns()-cpu;
    dec->Uninitialize();
    WelsDestroyDecoder(dec);
    for(int i=0;i<12;i++) printf("SW_FRAME index=%d bytes=%d ns=%lld\n",i,n,times[i]);
    FILE *f=fopen(argv[2],"wb");
    if(!f || fwrite(out.data(),1,out.size(),f)!=out.size() || fclose(f)) return 8;
    printf("SW_DONE frames=12 format=NV12 width=%d height=%d elapsed_ns=%lld process_ns=%lld rusage_ns=%lld\n",
           w,h,wall,consumed,used);
}

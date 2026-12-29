/* ROCK 4D / Suyin UVC + the three FP16 tennis heads on the original card.
 * Only JSON detections go to stdout. There is no motor or serial interface.
 */
#include <dlfcn.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <libuvc/libuvc.h>
#include <turbojpeg.h>
#include "rknn_api.h"

#define DEMO "/opt/rk3576-npu-demo/"
#define IMAGE_BYTES (640*640*3)
#define REQUIRE(expr) do { if (!(expr)) { fprintf(stderr,"failed line %d: %s\n",__LINE__,#expr);goto done; } } while (0)
#define API(fn) __typeof__(&rknn_##fn) fn=dlsym(lib,"rknn_"#fn); if(!fn){fprintf(stderr,"missing " #fn "\n");return 4;}
static unsigned char image[IMAGE_BYTES], source[IMAGE_BYTES];
static int grid[3]={20,40,160};
static uint64_t millis(void) {
    struct timespec t;
    if(clock_gettime(CLOCK_MONOTONIC,&t)) abort();
    return (uint64_t)t.tv_sec*1000+t.tv_nsec/1000000;
}
static int read_sample(void) {
    FILE *f=fopen(DEMO "input.ppm","rb");
    if(!f) return 0;
    unsigned char h[15];
    int ok=fread(h,1,sizeof(h),f)==sizeof(h) && !memcmp(h,"P6\n640 640\n255\n",15) &&
        fread(source,1,IMAGE_BYTES,f)==IMAGE_BYTES && fgetc(f)==EOF;
    fclose(f);
    return ok;
}
/* Exercise four inputs in memory. No camera frame is stored or modified. */
static void sample(int which) {
    memset(image,114,sizeof(image));
    if(which==3) return;
    for (int y=0;y<640;y++) for(int x=0;x<640;x++){
        int sx=which==1 ? 639-x : (which==2 ? x-266 : x);
        if(sx>=0 && sx<640)
            memcpy(image+3*(640*y+x),source+3*(640*y+sx),3);
    }
}
/* Negative codes are fatal, positive codes report a dropped frame. */
static int camera_frame(uvc_stream_handle_t *stream,tjhandle jpeg,uint64_t *stamp,uint32_t *seq){
    uvc_frame_t *frame=NULL;
    int ret=uvc_stream_get_frame(stream,&frame,120000);
    *stamp=millis();
    if(ret==UVC_ERROR_TIMEOUT) return 1;
    if(ret!=UVC_SUCCESS) return ret;
    if(!frame || !frame->data) return 2;
    *seq=frame->sequence;
    if(frame->data_bytes<4 || frame->data_bytes>2*1024*1024 ||
       frame->frame_format!=UVC_FRAME_FORMAT_MJPEG) return 3;
    int w=0,h=0,sub=0,cs=0;
    if(tjDecompressHeader3(jpeg,frame->data,frame->data_bytes,&w,&h,&sub,&cs)) return 4;
    if(w!=640 || h!=480) return 5;
    memset(image,114,sizeof(image));
    if(tjDecompress2(jpeg,frame->data,frame->data_bytes,image+80*640*3,640,0,480,
                     TJPF_RGB,TJFLAG_FASTDCT|TJFLAG_STOPONWARNING)) return 6;
    return 0;
}

static float clamp(float z){return z<0?0:(z>1?1:z);}
/* Only the highest confidence candidate for one class is used; it survives NMS. */
static int decode(rknn_output *o,int rows,int pad,float *b) {
    int level=-1,cell=-1;
    float best=-INFINITY;
    for(int i=0;i<3;i++) {
        int n=grid[i]*grid[i];
        if(!o[i].buf || o[i].size!=65*n*sizeof(__fp16)) return 0;
        const __fp16 *head=o[i].buf;
        for(int p=0;p<n;p++){
            float logit=head[64*n+p];
            if(!isfinite(logit)) return 0;
            if(logit>best){level=i;cell=p;best=logit;}
        }
    }
    if(level<0) return 0;
    b[4]=1.0f/(1.0f+expf(-best));
    int g=grid[level],n=g*g;
    const __fp16 *head=o[level].buf;
    for (int j=0;j<4;j++){
        float peak=-INFINITY,num=0,den=0;
        for(int k=0;k<16;k++){
            float v=head[(16*j+k)*n+cell];
            if(!isfinite(v)) return 0;
            if(v>peak) peak=v;
        }
        for(int k=0;k<16;k++){
            float w=expf((float)head[(16*j+k)*n+cell]-peak);
            num+=k*w;
            den+=w;
        }
        float v=(j%2 ? cell/g : cell%g)+0.5f+(j<2?-1:1)*num/den;
        float pixel=v*640/g;
        b[j]=clamp(j%2 ? (pixel-pad)/rows : pixel/640);
    }
    return 1;
}

int main(int argc,char **argv){
    int live=argc==3 && !strcmp(argv[1],"camera");
    if(!live || (strcmp(argv[2],"300") && strcmp(argv[2],"12"))) return 2;
    uint64_t end_ms=0;
    int frames=10000;
    const unsigned duration=(unsigned)atoi(argv[2])*1000u;
    int rc=1,active=0;
    unsigned char *model=NULL;
    FILE *f=NULL;
    rknn_context ctx=0;
    uvc_context_t *usb=NULL;
    uvc_device_t *dev=NULL;
    uvc_device_handle_t *cam=NULL;
    uvc_stream_handle_t *stream=NULL;
    uvc_stream_ctrl_t ctrl={0};
    tjhandle jpeg=NULL;
    void *lib=dlopen(DEMO "librknnrt.so",RTLD_NOW|RTLD_LOCAL);
    if(!lib){fprintf(stderr,"%s\n",dlerror());return 3;}
    API(init);API(query);API(set_core_mask);API(inputs_set);API(run);
    API(outputs_get);API(outputs_release);API(destroy);
    f=fopen(DEMO "tennis-rk3576-heads-fp16.rknn","rb");
    REQUIRE(f);
    model=malloc(6625925);
    REQUIRE(model && fread(model,1,6625925,f)==6625925 && fgetc(f)==EOF);
    fclose(f); f=NULL;
    REQUIRE(!init(&ctx,model,6625925,0,NULL));
    REQUIRE(!set_core_mask(ctx,RKNN_NPU_CORE_0));
    rknn_input_output_num count={0};
    REQUIRE(!query(ctx,RKNN_QUERY_IN_OUT_NUM,&count,sizeof(count)) && count.n_input==1 && count.n_output==3);
    rknn_tensor_attr input={0};
    REQUIRE(!query(ctx,RKNN_QUERY_INPUT_ATTR,&input,sizeof(input)) && input.n_elems==IMAGE_BYTES);
    for(unsigned j=0;j<3;j++){
        rknn_tensor_attr a={.index=j};
        REQUIRE(!query(ctx,RKNN_QUERY_OUTPUT_ATTR,&a,sizeof(a)) &&
                a.type==RKNN_TENSOR_FLOAT16 && a.fmt==RKNN_TENSOR_NCHW && a.n_dims==4 &&
                a.dims[0]==1 && a.dims[1]==65 && (int)a.dims[2]==grid[j] && (int)a.dims[3]==grid[j]);
    }
    if(live){
        jpeg=tjInitDecompress();
        REQUIRE(jpeg);
        REQUIRE(!uvc_init(&usb,NULL));
        REQUIRE(!uvc_find_device(usb,&dev,0x1e45,0x8022,NULL));
        REQUIRE(!uvc_open(dev,&cam));
        REQUIRE(!uvc_get_stream_ctrl_format_size(cam,&ctrl,UVC_FRAME_FORMAT_MJPEG,640,480,30));
        REQUIRE(!uvc_stream_open_ctrl(cam,&stream,&ctrl));
        REQUIRE(!uvc_stream_start(stream,NULL,NULL,0));
        active=1;
    } else {
        REQUIRE(read_sample());
    }
    unsigned previous=0;
    uint64_t lastgood=millis();
    int dropped=0;
    const char *kind[]={"original","mirror","shift","empty"};
    for(int i=0;i<frames;i++){
        uint64_t start=millis();
        uint32_t seq=0;
        if(live) {
            int problem=camera_frame(stream,jpeg,&start,&seq);
            if((end_ms && start>=end_ms) || access("aim/quit",F_OK)==0) break;
            if(!problem && end_ms && seq<=previous) problem=7;
            if(problem){
                fprintf(stderr,"gap code=%d seq=%u t=%llu age=%llu\n",problem,seq,
                    (unsigned long long)start,(unsigned long long)(start-lastgood));
                if(end_ms){
                    puts("{\"src\":\"camera_gap\"}");
                    REQUIRE(!fflush(stdout));
                }
                if(problem<0 || ++dropped>=4 || start-lastgood>=(end_ms?290u:550u)) goto done;
                continue;
            }
            if(!end_ms) end_ms=start+duration;
            dropped=0;
            lastgood=start;
            previous=seq;
        }else sample(i);
        rknn_input in={.index=0,.buf=image,.size=IMAGE_BYTES,.type=RKNN_TENSOR_UINT8,.fmt=RKNN_TENSOR_NHWC};
        rknn_run_extend opt={.timeout_ms=1500};
        rknn_output out[3]={{.index=0},{.index=1},{.index=2}};
        REQUIRE(!inputs_set(ctx,1,&in));
        REQUIRE(!run(ctx,&opt));
        REQUIRE(!outputs_get(ctx,3,out,NULL));
        float box[5]={0};
        int valid=decode(out,live?480:360,live?80:140,box);
        REQUIRE(!outputs_release(ctx,3,out));
        REQUIRE(valid);
        printf("{\"src\":\"%s\",\"seq\":%u,\"capture_ms\":%llu,\"detect_ms\":%llu,"
               "\"score\":%.8f,\"box\":[%.7f,%.7f,%.7f,%.7f]}\n", live?"camera":kind[i],
               live?seq:(unsigned)i,(unsigned long long)start,(unsigned long long)millis(),
               box[4],box[0],box[1],box[2],box[3]);
        REQUIRE(!fflush(stdout));
    }
    rc=0;
done:
    if(f) fclose(f);
    if(active && uvc_stream_stop(stream)!=UVC_SUCCESS)rc=1;
    if(stream)uvc_stream_close(stream);
    if(cam)uvc_close(cam);
    if(dev)uvc_unref_device(dev);
    if(usb)uvc_exit(usb);
    if(jpeg)tjDestroy(jpeg);
    if(ctx && destroy(ctx))rc=1;
    free(model);
    dlclose(lib);
    return rc;
}

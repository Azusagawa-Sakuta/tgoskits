// OpenH264 returns I420. Interleave chroma while dropping row padding.
#include "bench.h"
#include <wels/codec_api.h>

class Software {
    ISVCDecoder *decoder = nullptr;
    Byte *planes[3]{};
    SBufferInfo info{};

public:
    Software() {
        SDecodingParam config{};
        config.eEcActiveIdc = ERROR_CON_DISABLE;
        config.sVideoProperty.eVideoBsType = VIDEO_BITSTREAM_AVC;
        check(!WelsCreateDecoder(&decoder) && decoder, "cannot create OpenH264 decoder");
        if (decoder->Initialize(&config)) {
            WelsDestroyDecoder(decoder);
            throw std::runtime_error("cannot initialize OpenH264");
        }
    }

    ~Software() {
        decoder->Uninitialize();
        WelsDestroyDecoder(decoder);
    }

    void decode(Byte *src, int length, size_t pts, int width, int height) {
        info = {};
        info.uiInBsTimeStamp = pts;
        auto status = decoder->DecodeFrameNoDelay(src, length, planes, &info);
        const auto &fmt = info.UsrData.sSystemBuffer;
        check(status == dsErrorFree && info.iBufferStatus == 1 && info.uiOutYuvTimeStamp == pts
              && fmt.iWidth == width && fmt.iHeight == height && fmt.iFormat == videoFormatI420
              && planes[0] && planes[1] && planes[2]
              && fmt.iStride[0] >= width && fmt.iStride[1] >= width / 2,
              "invalid OpenH264 frame, layout or timestamp");
    }

    void copy(Byte *out, int width, int height) {
        const auto &stride = info.UsrData.sSystemBuffer.iStride;
        for (int y = 0; y < height; ++y)
            std::memcpy(out + y * width, planes[0] + y * stride[0], width);
        out += width * height;
        for (int y = 0; y < height / 2; ++y) {
            for (int x = 0; x < width / 2; ++x) {
                *out++ = planes[1][y * stride[1] + x];
                *out++ = planes[2][y * stride[1] + x];
            }
        }
    }
};

int main(int argc, char **argv) {
    return benchmark<Software>(argc, argv, "sw", false);
}

// Use the Rockchip userspace library. MPP owns the decoder and DMA buffers.
#include "bench.h"
#include <rk_mpi.h>

class Hardware {
    MppCtx ctx = nullptr;
    MppApi *api = nullptr;
    MppFrame frame = nullptr;

    void receive() {
        check(api->decode_get_frame(ctx, &frame) == MPP_OK && frame,
              "MPP output error or timeout");
    }

public:
    Hardware() {
        check(mpp_create(&ctx, &api) == MPP_OK, "mpp_create failed");
        // Each packet contains one complete access unit, without B pictures.
        RK_U32 split = 0, immediate = 1;
        RK_S64 timeout_ms = 2000;
        if (api->control(ctx, MPP_DEC_SET_PARSER_SPLIT_MODE, &split) != MPP_OK
            || api->control(ctx, MPP_DEC_SET_IMMEDIATE_OUT, &immediate) != MPP_OK
            || api->control(ctx, MPP_SET_OUTPUT_TIMEOUT, &timeout_ms) != MPP_OK
            || mpp_init(ctx, MPP_CTX_DEC, MPP_VIDEO_CodingAVC) != MPP_OK) {
            mpp_destroy(ctx);
            throw std::runtime_error("MPP H.264 setup failed");
        }
    }

    ~Hardware() {
        if (frame) mpp_frame_deinit(&frame);
        mpp_destroy(ctx);
    }

    void decode(Byte *src, int length, size_t pts, unsigned width, unsigned height) {
        MppPacket packet = nullptr;
        check(mpp_packet_init(&packet, src, length) == MPP_OK, "MPP packet init failed");
        mpp_packet_set_pts(packet, pts);
        auto status = api->decode_put_packet(ctx, packet);
        mpp_packet_deinit(&packet);
        check(status == MPP_OK, "MPP packet rejected");
        receive();
        if (mpp_frame_get_info_change(frame)) {
            // Accept MPP's internal buffer group. This event is not an output picture.
            mpp_frame_deinit(&frame);
            check(api->control(ctx, MPP_DEC_SET_INFO_CHANGE_READY, nullptr) == MPP_OK,
                  "MPP info change failed");
            receive();
        }
        check(!mpp_frame_get_info_change(frame) && !mpp_frame_get_errinfo(frame)
              && !mpp_frame_get_discard(frame) && mpp_frame_get_pts(frame) == RK_S64(pts)
              && mpp_frame_get_width(frame) == width && mpp_frame_get_height(frame) == height
              && mpp_frame_get_fmt(frame) == MPP_FMT_YUV420SP
              && !mpp_frame_get_offset_x(frame) && !mpp_frame_get_offset_y(frame),
              "invalid MPP frame, layout or timestamp");
    }

    void copy(Byte *out, size_t width, size_t height) {
        const size_t pitch = mpp_frame_get_hor_stride(frame);
        const size_t rows = mpp_frame_get_ver_stride(frame);
        MppBuffer buffer = mpp_frame_get_buffer(frame);
        check(buffer && pitch >= width && rows >= height
              && rows + height / 2 <= mpp_buffer_get_size(buffer) / pitch,
              "short MPP NV12 buffer");
        auto *src = static_cast<const Byte *>(mpp_buffer_get_ptr(buffer));
        check(src, "MPP buffer mapping failed");
        // MPP starts CPU read access in decode_get_frame. UV follows the padded Y plane.
        for (size_t y = 0; y < height; ++y)
            std::memcpy(out + width * y, src + pitch * y, width);
        for (size_t y = 0; y < height / 2; ++y)
            std::memcpy(out + width * (height + y), src + pitch * (rows + y), width);
        check(mpp_buffer_sync_ro_end(buffer) == MPP_OK, "MPP buffer sync failed");
        mpp_frame_deinit(&frame);
    }
};

int main(int argc, char **argv) {
    return benchmark<Hardware>(argc, argv, "hw", true);
}

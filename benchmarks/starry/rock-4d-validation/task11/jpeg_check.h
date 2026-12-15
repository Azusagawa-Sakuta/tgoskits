#pragma once
#include <stdint.h>
#include <stdlib.h>
#include <turbojpeg.h>

/* Never trust the UVC/V4L2 metadata for the encoded dimensions. A warning
 * (e.g. premature entropy-stream termination) must fail the whole frame. */
static int valid_mjpeg(const unsigned char *data, size_t size, int width, int height) {
    if (size < 4 || data[0] != 0xff || data[1] != 0xd8 ||
        data[size-2] != 0xff || data[size-1] != 0xd9)
        return 0;
    tjhandle decoder = tjInitDecompress();
    if (!decoder) return 0;
    int w, h, sub, cs, valid = 0;
    if (!tjDecompressHeader3(decoder, data, size, &w, &h, &sub, &cs) &&
        w == width && h == height && w > 0 && h > 0 && w <= 8192 && h <= 8192) {
        unsigned char *rgb = malloc((size_t)w * h * 3);
        if (rgb) {
            valid = !tjDecompress2(decoder, data, size, rgb, w, 0, h, TJPF_RGB,
                                   TJFLAG_STOPONWARNING);
            free(rgb);
        }
    }
    tjDestroy(decoder);
    return valid;
}

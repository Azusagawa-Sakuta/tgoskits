#!/usr/bin/env python3
"""Generate a deterministic 60-frame 1280x720 High Profile Annex-B H.264 stream.

Produces byte-for-byte identical output (no encoder version or host-dependent
SEI) suitable for verifying ROCK 4D VDPU383 hardware decoding via `mpi_dec_test`.
"""

import argparse
import hashlib
from pathlib import Path

WIDTH_MBS = 80   # 80 * 16 = 1280
HEIGHT_MBS = 45  # 45 * 16 = 720
TOTAL_MBS = WIDTH_MBS * HEIGHT_MBS

# 8 vertical BT.601 color bars kept within [16, 235] so I_PCM payloads contain
# no 0x00 bytes and cannot trigger Annex-B start-code emulation.
COLOR_BARS_YUV = (
    (235, 128, 128),  # White
    (210, 16, 146),   # Yellow
    (170, 166, 16),   # Cyan
    (145, 54, 34),    # Green
    (106, 202, 222),  # Magenta
    (81, 90, 240),    # Red
    (41, 240, 110),   # Blue
    (16, 128, 128),   # Black
)


class BitWriter:
    def __init__(self) -> None:
        self.buf = bytearray()
        self.cur = 0
        self.nbits = 0

    def write_bit(self, bit: int) -> None:
        self.cur = (self.cur << 1) | (bit & 1)
        self.nbits += 1
        if self.nbits == 8:
            self.buf.append(self.cur)
            self.cur = 0
            self.nbits = 0

    def write_bits(self, val: int, count: int) -> None:
        for shift in range(count - 1, -1, -1):
            self.write_bit((val >> shift) & 1)

    def write_ue(self, val: int) -> None:
        code = val + 1
        k = code.bit_length() - 1
        for _ in range(k):
            self.write_bit(0)
        self.write_bits(code, k + 1)

    def write_se(self, val: int) -> None:
        self.write_ue(-2 * val if val <= 0 else 2 * val - 1)

    def align_zero(self) -> None:
        while self.nbits != 0:
            self.write_bit(0)

    def write_bytes_aligned(self, data: bytes) -> None:
        assert self.nbits == 0
        self.buf.extend(data)

    def rbsp_trailing_bits(self) -> bytes:
        self.write_bit(1)
        self.align_zero()
        return bytes(self.buf)


def escape_rbsp(rbsp: bytes) -> bytes:
    out = bytearray()
    zeros = 0
    for byte in rbsp:
        if zeros >= 2 and byte <= 3:
            out.append(3)
            zeros = 0
        out.append(byte)
        zeros = zeros + 1 if byte == 0 else 0
    return bytes(out)


def annexb_nal(header: int, rbsp: bytes) -> bytes:
    return b"\x00\x00\x00\x01" + bytes([header]) + escape_rbsp(rbsp)


def build_sps_nal() -> bytes:
    w = BitWriter()
    w.write_bits(100, 8)          # profile_idc = High (100)
    w.write_bits(0, 8)            # constraint flags
    w.write_bits(31, 8)           # level_idc = 3.1
    w.write_ue(0)                 # seq_parameter_set_id
    w.write_ue(1)                 # chroma_format_idc = 4:2:0
    w.write_ue(0)                 # bit_depth_luma_minus8
    w.write_ue(0)                 # bit_depth_chroma_minus8
    w.write_bit(0)                # qpprime_y_zero_transform_bypass_flag
    w.write_bit(0)                # seq_scaling_matrix_present_flag
    w.write_ue(4)                 # log2_max_frame_num_minus4 (8-bit frame_num)
    w.write_ue(2)                 # pic_order_cnt_type = 2
    w.write_ue(1)                 # max_num_ref_frames = 1
    w.write_bit(0)                # gaps_in_frame_num_value_allowed_flag
    w.write_ue(WIDTH_MBS - 1)     # pic_width_in_mbs_minus1
    w.write_ue(HEIGHT_MBS - 1)    # pic_height_in_map_units_minus1
    w.write_bit(1)                # frame_mbs_only_flag
    w.write_bit(1)                # direct_8x8_inference_flag
    w.write_bit(0)                # frame_cropping_flag
    w.write_bit(0)                # vui_parameters_present_flag
    return annexb_nal(0x67, w.rbsp_trailing_bits())


def build_pps_nal() -> bytes:
    w = BitWriter()
    w.write_ue(0)                 # pic_parameter_set_id
    w.write_ue(0)                 # seq_parameter_set_id
    w.write_bit(0)                # entropy_coding_mode_flag = CAVLC
    w.write_bit(0)                # bottom_field_pic_order_in_frame_present_flag
    w.write_ue(0)                 # num_slice_groups_minus1
    w.write_ue(0)                 # num_ref_idx_l0_default_active_minus1
    w.write_ue(0)                 # num_ref_idx_l1_default_active_minus1
    w.write_bit(0)                # weighted_pred_flag
    w.write_bits(0, 2)            # weighted_bipred_idc
    w.write_se(0)                 # pic_init_qp_minus26
    w.write_se(0)                 # pic_init_qs_minus26
    w.write_se(0)                 # chroma_qp_index_offset
    w.write_bit(0)                # deblocking_filter_control_present_flag
    w.write_bit(0)                # constrained_intra_pred_flag
    w.write_bit(0)                # redundant_pic_cnt_present_flag
    return annexb_nal(0x68, w.rbsp_trailing_bits())


def build_idr_ipcm_nal() -> bytes:
    mb_payloads = [bytes([y] * 256 + [u] * 64 + [v] * 64) for (y, u, v) in COLOR_BARS_YUV]
    w = BitWriter()
    w.write_ue(0)                 # first_mb_in_slice
    w.write_ue(7)                 # slice_type = I (all I)
    w.write_ue(0)                 # pic_parameter_set_id
    w.write_bits(0, 8)            # frame_num = 0
    w.write_ue(0)                 # idr_pic_id = 0
    w.write_bit(0)                # no_output_of_prior_pics_flag
    w.write_bit(0)                # long_term_reference_flag
    w.write_se(0)                 # slice_qp_delta
    for _mb_y in range(HEIGHT_MBS):
        for mb_x in range(WIDTH_MBS):
            w.write_ue(25)        # mb_type = I_PCM
            w.align_zero()
            w.write_bytes_aligned(mb_payloads[(mb_x * len(COLOR_BARS_YUV)) // WIDTH_MBS])
    return annexb_nal(0x65, w.rbsp_trailing_bits())


def build_p_skip_nal(frame_num: int) -> bytes:
    w = BitWriter()
    w.write_ue(0)                 # first_mb_in_slice
    w.write_ue(5)                 # slice_type = P (all P)
    w.write_ue(0)                 # pic_parameter_set_id
    w.write_bits(frame_num, 8)    # frame_num
    w.write_bit(0)                # num_ref_idx_active_override_flag
    w.write_bit(0)                # ref_pic_list_modification_flag_l0
    w.write_bit(0)                # adaptive_ref_pic_marking_mode_flag
    w.write_se(0)                 # slice_qp_delta
    w.write_ue(TOTAL_MBS)         # mb_skip_run = 3600
    return annexb_nal(0x41, w.rbsp_trailing_bits())


def generate_stream(frames: int) -> bytes:
    if frames < 1 or frames > 256:
        raise ValueError("frames must be in 1..=256")
    out = bytearray()
    out.extend(build_sps_nal())
    out.extend(build_pps_nal())
    out.extend(build_idr_ipcm_nal())
    for frame_num in range(1, frames):
        out.extend(build_p_skip_nal(frame_num))
    return bytes(out)


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate a deterministic 720p H.264 Annex-B sample.")
    parser.add_argument("output", nargs="?", default="gen_720p.h264", help="Output .h264 file path")
    parser.add_argument("--frames", type=int, default=60, help="Frame count (default: 60)")
    args = parser.parse_args()

    data = generate_stream(args.frames)
    out_path = Path(args.output)
    out_path.write_bytes(data)
    digest = hashlib.sha256(data).hexdigest()
    print(f"{out_path}: {len(data)} bytes ({args.frames} frames, 1280x720), sha256={digest}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

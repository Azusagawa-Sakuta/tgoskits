# RK3576 VDPU383 硬件解码验证工具与可复现构建说明

本目录提供在 Radxa ROCK 4D（RK3576）ChenlongOS 上验证 `/dev/mpp_service`（`VPU_CLIENT_RKVDEC`）与 `/proc/vdpu383` 的用户态基础校验工具、字节级确定的 720p H.264 Annex-B 生成脚本与通用 `ffmpeg` 示例命令，以及能够正常退出（退出码 `0`）的上游 `rockchip-linux/mpp` 构建配置。

## 1. 720p H.264 测试样本与获取方式

### 1.1 确定性可复现样本生成器（`gen_720p_h264.py`）

为避免不同版本 `ffmpeg` / `libx264` 因 SEI 版本字符串和码控版本差异导致输入哈希不一致，本目录提供了零外部编码器依赖的生成脚本 `gen_720p_h264.py`（生成 1 帧 `1280×720` High Profile `I_PCM` IDR + 59 帧 `P_Skip`，共 60 帧 Annex-B 裸流）：

```bash
python3 gen_720p_h264.py gen_720p.h264
sha256sum gen_720p.h264
```

- **生成工具与版本**：仓库内 [gen_720p_h264.py](gen_720p_h264.py)（使用 `Python 3.10.12` 验证，无第三方库或外部编码器版本差异）。
- **固定输出规格**：`1,390,280` 字节（`1280×720`，60 帧），SHA-256 为 `dbf6737f7ba840debdacffa5a0ccbf0f5307707aad6b6cbd7ba409371368efe1`。
- **实板基础解码记录**（工具 `rockchip-linux/mpp` `9b56348` `mpi_dec_test_dyn -t 7`，解码 `60` 帧）：
  - 无文件输出：`decode 60 frames time 209 ms delay 141 ms fps 285.81`、`test success max memory 10.11 MB`，退出码 `0`。
  - 输出 NV12（`-o /tmp/gen_hw.yuv`）：`decode 60 frames time 2936 ms delay 147 ms fps 20.43`、`test success max memory 16.17 MB`，产出 `/tmp/gen_hw.yuv`（`82,944,000` 字节，`1280×720×1.5×60`），退出码 `0`。

### 1.2 通用 `ffmpeg` 示例命令与历史归档素材说明

如需测试带 CABAC 与多参考/B 帧的动态场景，可使用 `ffmpeg`（`libx264`）现场生成示例码流：

```bash
ffmpeg -y -f lavfi -i testsrc2=size=1280x720:rate=30 -t 2 \
  -c:v libx264 -profile:v high -pix_fmt yuv420p -f h264 test_720p.h264
```

- **示例命令 vs 实测归档素材差异**：上述命令行仅作**通用示例命令**；由于 `libx264` 会向裸流 SEI 写入宿主构建版本号且不同版本 `testsrc2` / 码控实现存在差异，不同主机生成的字节大小与哈希并不固定（例如 FFmpeg 9.0.2 下实测生成 `760,543` 字节、SHA-256 `2f59b21faed47441dd3864f7b6864dd53a6a5e282f864786a918122b66fa39ae`）。
- **归档素材实板记录**：板上保留的归档测试素材 `/opt/vdpu383-test/test_720p.h264` 由 `x264 - core 163 r3060 5db6aa6` 预先编码生成（`138,766` 字节，SHA-256 `f1f38a5750d5a55fbedc7ec7526607cba3c8e6382f163d1c66b53d3aa70e689d`）；`mpi_dec_test -t 7 -n 60` 会在读到码流尾后自动回绕补足 60 帧。无论采用 `gen_720p_h264.py`、上述归档素材或现场 `ffmpeg` 生成的任意有效 720p High Profile 码流，均可通过同一命令行完成硬解并正常退出 `0`。

## 2. 上游 MPP 构建配置与 `mpi_dec_test` 退出异常说明

### 2.1 静态链接退出异常原因

上游 `rockchip-linux/mpp`（`develop` `9b56348`）包含两套单实例表：
- `utils/utils_singleton.c` 使用 `__attribute__((constructor(65534)))` 注册 `atexit(utils_singleton_deinit)`；
- `osal/mpp_singleton.c` 使用 `__attribute__((constructor(65535)))` 注册 `atexit(mpp_singleton_deinit)`。

若将 `librockchip_mpp.a` 与 `utils` 静态链接进同一个 ELF，`ld` 会按构造优先级数值先后在 `.init_array` 排序（先 `65534` 后 `65535`）；进程退出时 `atexit` 按 LIFO 逆序先执行 `mpp_singleton_deinit()`（触发 `mem_pool_srv_deinit` 释放全局 `mpp_mem_pool`），随后执行 `utils_singleton_deinit()` 时再次释放已销毁的内存池，导致静态链接产物在全部帧解码成功后于 `exit()` 阶段触发 `SIGSEGV`（退出码 `139`）。

### 2.2 能够正常退出的构建方式（无需修改上游源码）

采用上游 CMake 默认的共享库构建配置（`-DBUILD_SHARED_LIBS=ON`），使 `librockchip_mpp.so.1` 先于主程序加载并注册 `atexit`，退出时 LIFO 先清理 `utils_singleton`、再销毁 `mpp_singleton`；ROCK 4D 根文件系统已内置 `/lib/ld-musl-aarch64.so.1`（直接提供动态链接加载器与 `libc.so`）。

```bash
git clone --depth 1 https://github.com/rockchip-linux/mpp.git mpp
git -C mpp checkout 9b56348

cmake -S mpp -B mpp_build \
  -DCMAKE_TOOLCHAIN_FILE="$(pwd)/aarch64-linux-musl.cmake" \
  -DCMAKE_BUILD_TYPE=Release \
  -DBUILD_SHARED_LIBS=ON \
  -DCMAKE_C_FLAGS="-DARMLINUX -Dlinux" \
  -DCMAKE_CXX_FLAGS="-DARMLINUX -Dlinux" \
  -DRKPLATFORM=ON

cmake --build mpp_build -j"$(nproc)" --target rockchip_mpp mpi_dec_test mpp_info_test
```

产物位于：
- `mpp_build/mpp/librockchip_mpp.so.0`（板端同时建立符号链接 `librockchip_mpp.so.1 -> librockchip_mpp.so.0`）
- `mpp_build/test/mpi_dec_test`
- `mpp_build/test/mpp_info_test`

### 2.3 板端运行命令与实测退出码

```sh
# 无文件输出（60 帧）
LD_LIBRARY_PATH=/opt/vdpu383-test /opt/vdpu383-test/mpi_dec_test_dyn -t 7 -i /opt/vdpu383-test/test_720p.h264 -n 60
echo "EXIT_CODE=$?"

# 输出完整 60 帧 NV12 到 /tmp
LD_LIBRARY_PATH=/opt/vdpu383-test /opt/vdpu383-test/mpi_dec_test_dyn -t 7 -i /opt/vdpu383-test/test_720p.h264 -o /tmp/hw_chk.yuv -n 60
echo "EXIT_CODE=$?"
ls -l /tmp/hw_chk.yuv
cat /proc/vdpu383
```

在同步最新 `origin/rk3576/integration`（含 GMAC）并构建的 ROCK 4D 内核（`starryos_vdpu383.bin`，SHA-256 `09e94d1ce75f1901200a51e031906f84a92dc4a7841f6be8db8440d11270f48d`）上实测结果如下：
- 确定性样本 `gen_720p.h264`（`1,390,280` 字节，SHA-256 `dbf6737f7ba840debdacffa5a0ccbf0f5307707aad6b6cbd7ba409371368efe1`）：
  - 无文件输出（60 帧）：`decode 60 frames time 209 ms delay 141 ms fps 285.81`、`test success max memory 10.11 MB`，退出码 `0`；
  - 输出 NV12（60 帧）：`decode 60 frames time 2936 ms delay 147 ms fps 20.43`、`test success max memory 16.17 MB`，产出 `/tmp/gen_hw.yuv`（`82,944,000` 字节），退出码 `0`。
- 归档样本 `test_720p.h264`（`138,766` 字节）：
  - 无文件输出（60 帧）：`decode 60 frames time 111 ms delay 19 ms fps 537.93`、`test success max memory 14.15 MB`，退出码 `0`；
  - 输出 NV12（60 帧）：`decode 60 frames time 2805 ms delay 16 ms fps 21.38`、`test success max memory 16.17 MB`，产出 `/tmp/hw_chk.yuv`（`82,944,000` 字节），退出码 `0`。
- 解码前后运行 `/opt/vdpu383-test/vdpu383_probe` 均通过（退出码 `0`），最终 `/proc/vdpu383` 读数为：`available: true`、`faulted: false`、`submitted: 686`、`completed: 686`、`irq_handled: 687`（含上电预热 1 次）、`hw_errors: 0`、`timeouts: 0`、`retained_dma: 0`。

## 3. 基础内核能力与会话生命周期校验工具（`vdpu383_probe.c`）

`vdpu383_probe.c` 不依赖外部库，仅通过 Linux `/dev/mpp_service` ioctl 与 `/proc/vdpu383` 校验：
1. `/proc/vdpu383` 可读且 `available: true`、`faulted: false`；
2. `MPP_CMD_PROBE_HW_SUPPORT` 返回位包含 `VPU_CLIENT_RKVDEC`（`1 << 9 = 0x200`）；
3. `MPP_CMD_QUERY_CMD_SUPPORT` 返回 `0`（触发旧版命令集兼容路径）；
4. 连续 8 轮 `open -> INIT_CLIENT_TYPE(9) -> QUERY_HW_ID -> 空 POLL 返回 EINVAL -> RESET_SESSION -> close` 会话创建与销毁循环全部通过。

交叉编译与运行：

```bash
/opt/aarch64-linux-musl-cross/bin/aarch64-linux-musl-gcc \
  -O2 -Wall -Wextra -Werror -static vdpu383_probe.c -o vdpu383_probe
```

板端执行 `/opt/vdpu383-test/vdpu383_probe` 实测输出 `hw_support=0x00000200`、`rkvdec hw_id=0x38321746`、`vdpu383_probe: all capability and session lifecycle checks passed`，退出码 `0`。

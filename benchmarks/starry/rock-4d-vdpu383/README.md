# ROCK 4D 上的 H.264 硬件解码

2026-12-14 在同一台 RK3576、同一次 ChenlongOS 启动中，VDPU383 和 OpenH264 2.6.0 对同一段 H.264 片源的 **12 帧均一致**。硬件输出按帧号 0 至 11 排列，分辨率为 320 × 192，格式为 NV12。串口回收的 1,105,920 字节与板上软件输出和主机 FFmpeg 7.1.6 的结果逐字节相同。默认内核不运行此项自测。独立分支的构建配置使用集成基线已有的外设，省去实测组合内核额外启用的网卡特性 `ax-driver/rk-gmac`。解码输入、驱动和对照数据保持不变。

## 1. 实板结果

### 1.1 解码与计时

两条路径都以输出紧密排列的 NV12 为终点。以 24 fps 播放这 12 帧需要 0.5 秒。最后一列用这段相同的时长折算单核 CPU 占比，便于比较。

| 路径 | 正式帧数 | 解码墙钟时间 | CPU 时间 | 解码期间单核占比 | 24 fps 折算 |
| --- | ---: | ---: | ---: | ---: | ---: |
| [板端 OpenH264](results/software-after.txt) | 12 | 15.187 ms | 15.201 ms | 100.09% | 3.040% |
| [板端 VDPU383](results/hardware-after.txt) | 12 | 21.454 ms | 21.434 ms | 99.91% | 4.287% |

驱动记录一次预热成功，构造和预热合计 2.237 ms。随后 12 次正式任务的完成状态均为 `irq=0x1`。这里的 `irq` 是轮询读出的状态寄存器值，驱动未使用中断休眠等待。当前硬解路径在这段短片上消耗了更多 CPU 时间。时钟 `0x144` 的设频请求仍返回 `InvalidArg`，实际频率未确认。本次验证了解码正确性，没有证明加速、长期稳定性或节能收益。

### 1.2 离线复核

[压缩的驱动记录](results/capture-after.log.gz) 保留同一次启动的预热、逐帧状态、计时、全部 8,640 段合成像素和设备时钟告警，已去掉终端颜色及其他启动信息。可在仓库根目录使用 Python 3、gzip 和 FFmpeg 复核，不需要连接板子。若只核对摘要，可单独使用第二条 `compare.py` 命令及前面的变量定义。

```sh
set -eu
B=benchmarks/starry/rock-4d-vdpu383
H=drivers/ax-driver/src/vdpu383/clip.h264
D=$(mktemp -d)
gzip -dc "$B/results/capture-after.log.gz" > "$D/capture.log"
ffmpeg -v error -i "$H" -pix_fmt nv12 -f rawvideo "$D/reference.nv12"
sha256sum "$H" "$D/reference.nv12"
python3 -B "$B/compare.py" "$H" "$D/reference.nv12" "$B/results/software-after.txt" "$D/capture.log"
python3 -B "$B/inspect_pixels.py" "$D/reference.nv12" "$D/capture.log"
python3 -B "$B/compare.py" "$H" - "$B/results/software-after.txt" "$B/results/hardware-after.txt"
(cd "$B" && python3 -B -m unittest -v test_compare)
```

预期结果为 `completed=12 equal=12`、`PASS`，并且 `inspect_pixels.py` 报告全部 NV12 字节相同。片源 SHA-256 为 `034eac00768d74ff37d34cd5bf28628972b86b98dcf5a36564eb3364c9e7b5f2`，完整输出为 `7cb688c102a9a1de98e8591e2711559fe5a1be600fcd3b4d350d4af77ff0311d`。

## 2. 解码路径

### 2.1 测试范围

[片源](../../../drivers/ax-driver/src/vdpu383/clip.h264) 是 49,353 字节的 Annex B 文件。12 帧包含不同的合成图案，每帧都有独立的 SPS、PPS 和一个 IDR 切片。输入为 8 位逐行 4:2:0 Baseline，使用 CAVLC，禁用去块滤波。输出按显示顺序存放，每帧 92,160 字节，其中 61,440 字节为亮度，30,720 字节为交错的 UV。

现有 JPEG 解码器的寄存器和参数不同。本验证通过可选的内核自测将固定文件放入镜像，保持现有 JPEG 路径和默认启动配置。没有新增用户态 MPP H.264 接口，也没有验证 CABAC、P/B 帧、隔行视频或更高分辨率。不能把这个结果推广到任意视频文件。

### 2.2 上电初始化

[旧记录](results/hardware.txt) 中每帧都报告完成，12 个摘要却全部与 [软件基线](results/software.txt) 不符。再次冷启动后，串口收全并通过摘要校验的前 10 帧均在每组 8 行中的第 5 行出现差异，每帧 11,520 字节。另两帧的串口数据不全，未用于统计。这个特征与 [RK3576 H.264 上电问题的独立分析](https://github.com/gregordinary/device-ref/blob/main/rk3576/h264-power-up-erratum.md) 一致。

[Decoder::new](../../../drivers/vpu/rockchip-vdpu383/src/lib.rs) 在提交正式片源之前调用 [prime](../../../drivers/vpu/rockchip-vdpu383/src/warmup.rs)。它依据 [Rockchip 的 RK3576 初始化任务](https://github.com/rockchip-linux/kernel/blob/develop-6.1/drivers/video/rockchip/mpp/hack/mpp_hack_rk3576.c)，用私有 DMA 页提交一次 32×32 的预热任务，逐字节核对 1,024 个亮度样本是否均为 `0x51`。这张图不计入 12 帧或解码时间。预热失败会阻止正式提交。固定数据的授权见 [NOTICE-RK3576](../../../drivers/vpu/rockchip-vdpu383/NOTICE-RK3576)。

### 2.3 正式解码

[probe](../../../drivers/ax-driver/src/vdpu383/mod.rs) 读取设备树并检查两个硬件窗口、时钟、复位、电源域和两路 MMU 状态。仅在设备独占、允许直接 DMA 时提交任务。[Decoder::decode](../../../drivers/vpu/rockchip-vdpu383/src/lib.rs) 解析码流，填写参数表并提交寄存器。轮询限时 100 毫秒，仅完成位有效且无错误时才复制输出。已提交的任务超时或返回错误时，驱动隔离仍可能由硬件访问的工作区，需复位后重新初始化。

寄存器和参数包参考 [Linux VDPU383 H.264 驱动](https://github.com/torvalds/linux/blob/master/drivers/media/platform/rockchip/rkvdec/rkvdec-vdpu383-h264.c)、[寄存器定义](https://github.com/torvalds/linux/blob/master/drivers/media/platform/rockchip/rkvdec/rkvdec-vdpu383-regs.h)、[Rockchip MPP HAL](https://github.com/rockchip-linux/mpp/blob/develop/mpp/hal/rkdec/h264d/hal_h264d_vdpu383.c) 及 [BSP 时钟定义](https://github.com/rockchip-linux/kernel/blob/develop-6.1/drivers/clk/rockchip/clk-rk3576.c)。本板沿用厂商设备树的时钟编号。

## 3. 实板复跑

### 3.1 板端软件解码

Linux 主机准备 Python 3、curl、dpkg-deb 和 AArch64 C++ 交叉编译器。可选的重新编码还需要 x264。在仓库根目录执行以下命令。仓库中固定了实际送入硬件的 [Annex B 文件](../../../drivers/ax-driver/src/vdpu383/clip.h264)，换用其他版本 x264 可能产生不同字节。两条解码路径务必使用同一份输入。

```sh
set -eu
B="$PWD/benchmarks/starry/rock-4d-vdpu383"
H="$PWD/drivers/ax-driver/src/vdpu383/clip.h264"
D=$(mktemp -d)
cd "$D"
cp "$H" clip.h264
echo '034eac00768d74ff37d34cd5bf28628972b86b98dcf5a36564eb3364c9e7b5f2  clip.h264' | sha256sum -c -
# Optional regeneration in a separate directory.
# mkdir regen
# (cd regen && python3 "$B/make_clip.py")
# cmp clip.h264 regen/clip.h264
deb=libopenh264-dev_2.6.0+dfsg-2_arm64.deb
curl -fLO "https://deb.debian.org/debian/pool/main/o/openh264/$deb"
echo "6adcd1be26c5accec68671f6cefb0c923d421351aec41feff4a8dfd1340cd8bd  $deb" | sha256sum -c -
dpkg-deb -x "$deb" arm64
aarch64-linux-gnu-g++ -static -O2 -Wall -Wextra -Werror -Iarm64/usr/include \
    "$B/software.cpp" arm64/usr/lib/aarch64-linux-gnu/libopenh264.a -pthread -s -o software
```

将 `software` 和 `clip.h264` 传入板端临时目录，在该目录中执行以下命令。保留输出文件，重启前将 `sw.log` 和 `sw.nv12` 取回主机。

```sh
set -e
chmod +x software
./software clip.h264 sw.nv12 > sw.log
sha256sum sw.nv12 clip.h264 >> sw.log
i=0
while [ "$i" -lt 12 ]; do
    printf 'SW_HASH %s ' "$i" >> sw.log
    dd if=sw.nv12 bs=92160 skip="$i" count=1 2>/dev/null | sha256sum >> sw.log
    i=$((i+1))
done
cat sw.log
```

### 3.2 板端硬解码

在仓库根目录用项目工具构建。本次使用 [capture.toml](capture.toml) 以便导出完整像素。仅需摘要和计时可换用 [build.toml](build.toml)。正式片源由 `include_bytes!` 嵌入，修改片源后需要重新编译并同步更新软件测试输入。

```sh
B=benchmarks/starry/rock-4d-vdpu383
cargo xtask starry build --preset rock-4d -c "$B/capture.toml"
sha256sum target/aarch64-unknown-none-softfloat/release/starryos.bin
```

用 ROCK 4D 的调试串口以 1500000 8N1 从冷启动前开始录制 `hw.log`。设备树须启用 `rockchip,rkv-decoder-rk3576`。将已校验镜像、匹配的设备树和入口装入内存，用原板支持的启动方法试运行一次，保留原卡默认内核。自测在 `PostKernel` 阶段自动执行，不需要摄像头或用户态指令。等待 `VDPU383_DONE` 和系统提示符。只分析同一次启动，保留错误行。

本轮从内存启动的镜像大小为 10,997,760 字节，SHA-256 为 `7b4ec9c91c82c6a92c07f4a3c70cc8b018b5ca5920b435be302c0241e2d47ead`。该摘要用于标识本次实测。复建时应核对本地文件与传输到板上的内容，构建环境不同可能改变镜像摘要。

在仓库根目录准备好同一轮的 `sw.nv12`、`sw.log`、`hw.log`。最后一条检查只适用于导出完整像素的镜像。

```sh
B=benchmarks/starry/rock-4d-vdpu383
H=drivers/ax-driver/src/vdpu383/clip.h264
python3 -B "$B/compare.py" "$H" sw.nv12 sw.log hw.log
python3 -B "$B/inspect_pixels.py" sw.nv12 hw.log
```

[compare.py](compare.py) 校验预热、输入摘要、帧号、分辨率、大小、完成位、像素摘要和 CPU 采样。[inspect_pixels.py](inspect_pixels.py) 对每帧的 720 个 128 字节片段逐个检查偏移与顺序，重新计算摘要，再分别比较 Y、U、V。任何丢段都要求重新采集，不能用参考像素补齐。

### 3.3 计时口径

[software.cpp](software.cpp) 用进程 CPU 时钟统计解码和 I420 转 NV12，另记单调时钟与 `getrusage`。硬件路径的 `run_clip` 通过 [调度器快照](../../../components/ax-task/src/sched/system/task_system/thread_api.rs) 读取同一线程在每次调用前后的 CPU 时间，包含解析、提交、同步轮询和 DMA 输出复制。每帧的墙钟时间包住两次采样。两条路径都排除文件读写、摘要校验和打印。硬件单独记录构造和预热的耗时 `setup_ns`，最后才批量导出合成视频的像素。

`busy_percent` 是 CPU 时间与对应解码墙钟之比。两个时钟的采样位置略有差异，短片软件读数可能略超 100%。`24fps one_core_estimate` 按相同的 0.5 秒播放时长折算单核占比，不能当作全系统实测利用率或持续播放性能。单次短片数据只用于对照。

### 3.4 回归检查

原集成环境中的验证包含涉及的 21 个包的标准库测试、`ax-driver` 的 61 项静态检查、`rockchip-vdpu383` 的静态检查及 5 个离线日志测试。[test_compare.py](test_compare.py) 在缺少预热、丢段、乱序、摘要损坏或 CPU 数据无效时要求校验失败，并保留修复前样本作为反例。

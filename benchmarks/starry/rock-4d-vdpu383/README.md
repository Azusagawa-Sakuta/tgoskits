# ROCK 4D 上的 H.264 解码基准与像素回归

本目录用 OpenH264 和 Rockchip MPP 解码同一份 Annex B 码流，再用主机 FFmpeg 逐帧核对两份紧密排列的 NV12。**ChenlongOS 实板验证待做。** 待 [#45](https://github.com/MF-B/tgoskits/pull/45) 合并后同步 `rk3576/integration`，在同一块板上跑完六组。旧内核自测的像素与耗时无法证明新接口的结果。

## 1. 测试条件

两条路径都逐帧提交，每次得到一帧后再提交下一帧。这个基准测量单路同步解码延迟和对应吞吐量。异步流水线的峰值吞吐量、B 帧重排和设备功耗不在测试范围内。

### 1.1 码流矩阵

[make_clip.py](make_clip.py) 用 FFmpeg 的 `testsrc2` 和单线程 libx264 生成 24 fps、逐行、8 位 4:2:0、单切片 Baseline 码流。每个目录包含一份 `clip.h264` 和记录宽、高、预热帧数及正式帧数的 `params`。

| 分辨率 | 全 IDR | I/P |
| --- | --- | --- |
| 320 × 192 | `320x192-idr` | `320x192-ip` |
| 1280 × 720 | `1280x720-idr` | `1280x720-ip` |
| 1920 × 1080 | `1920x1080-idr` | `1920x1080-ip` |

默认每组连续解码 4 帧预热和 24 帧正式样本。I/P 组每个阶段以 IDR 开始，其余均为 P 帧。生成和验收都会用 `ffprobe` 核对每帧尺寸、帧型和关键帧标记，并检查 NAL 单元类型。不同编码器版本可能生成不同字节，保留同一批文件及 SHA-256。

### 1.2 计时口径

[bench.h](bench.h) 预先读入码流，按 AUD 分帧并分配输出缓冲区。每组只初始化一次解码器，预热后保留上下文。两个阶段都用 `CLOCK_MONOTONIC` 分别记录解码与输出复制纳秒数，另用 `CLOCK_PROCESS_CPUTIME_ID` 采集整个解码循环的进程 CPU 时间，含进程内工作线程。文件读取、初始化、输出写入和摘要计算均在循环外。

每帧延迟是解码与复制之和。平均延迟取算术平均，P95 取升序第 `ceil(0.95 × N)` 项，吞吐量为帧数除以总延迟秒数。正式加速比为软件总延迟除以硬件总延迟。每阶段另报解码、复制、CPU 和文件写入总毫秒数，写入包含刷新用户态缓冲区，不保证持久化。默认正式样本只有 24 帧，尾延迟容易受调度影响。

[software.cpp](software.cpp) 通过 OpenH264 的 `DecodeFrameNoDelay` 取出 I420，复制时交错 U、V。[hardware.cpp](hardware.cpp) 通过 `decode_put_packet` 和 `decode_get_frame` 提交并等待，解码时间包含库内部的解析、数据传递和同步。复制时间包含按水平和垂直步幅裁去填充、结束缓冲区读访问及释放帧。两端都校验输出时间戳、像素格式和可见尺寸。

## 2. 主机复现

在仓库根目录使用 Linux、Python 3、FFmpeg 与 ffprobe、C++17 编译器和 OpenH264 开发库。以下命令共用临时目录，交叉构建另需 CMake、curl、dpkg-deb 及 AArch64 GNU 工具链。

### 2.1 生成素材

默认生成六组，指定 `--case 1920x1080-ip` 可单独生成一组。使用 `--warmup` 和 `--frames` 调整两个阶段的长度，每阶段至少两帧。重新生成时选择新的目标目录，避免混用旧输出。

```sh
set -eu
B="$PWD/benchmarks/starry/rock-4d-vdpu383"
D=$(mktemp -d)
ffmpeg -version | head -1
python3 -B "$B/make_clip.py" "$D/cases"
(cd "$B" && python3 -B -m unittest -v test_compare)
```

### 2.2 软件回归

主机已安装 `libopenh264-dev` 时可直接编译。每次只保存一组原始像素。主机使用 OpenH264 2.6.0 与 FFmpeg 7.1.6 复核时，六组共 168 帧逐字节相同。这里的 `--software-only` 只验证软件和参考解码器。

```sh
mkdir "$D/host"
cp "$B/run.sh" "$D/host/"
g++ -std=c++17 -O2 -Wall -Wextra -Werror "$B/software.cpp" -lopenh264 -pthread -o "$D/host/software"
for c in "$D"/cases/*; do
    sh "$D/host/run.sh" --software-only "$c"
    python3 -B "$B/compare.py" --software-only "$c"
    rm "$c/sw.nv12"
done
```

[test_compare.py](test_compare.py) 在主机上检查阶段混入、错误计数、帧序、尺寸、CPU 采样和像素损坏的拒绝路径。它使用合成日志验证判定规则，实际中断、DMA 和硬件输出均需板上验证。

## 3. ChenlongOS 实板验证

以下步骤依赖 #45 提供的 `/dev/mpp_service`、`/dev/dma_heap`、`/proc/device-tree/compatible` 和 `/proc/vdpu383`。接口依据 #45 的 `6f018f89f`，合并后应复核计数器字段和 `rock-4d` 预设中的 `vdpu383` 功能。

### 3.1 构建用户程序

两端都使用 AArch64 静态链接。OpenH264 选用 Debian 的 2.6.0 开发包，硬件程序使用 [Rockchip MPP](https://github.com/rockchip-linux/mpp/tree/9b56348cc61393c84662e6d6dd78feae67773a36) 的用户态库。以下命令在主机执行，构建产物留在临时目录。

```sh
mkdir "$D/board" "$D/mpp"
cp "$B/run.sh" "$D/board/"
deb=libopenh264-dev_2.6.0+dfsg-2_arm64.deb
curl -fsSL "https://deb.debian.org/debian/pool/main/o/openh264/$deb" -o "$D/$deb"
echo "6adcd1be26c5accec68671f6cefb0c923d421351aec41feff4a8dfd1340cd8bd  $D/$deb" | sha256sum -c -
dpkg-deb -x "$D/$deb" "$D/arm64"
aarch64-linux-gnu-g++ -std=c++17 -O2 -Wall -Wextra -Werror -I"$D/arm64/usr/include" \
    "$B/software.cpp" "$D/arm64/usr/lib/aarch64-linux-gnu/libopenh264.a" \
    -static -pthread -s -o "$D/board/software"
```

MPP 的静态库由固定提交的源码构建。应用只调用库接口，驱动、时钟和中断处理由内核提供。

```sh
rev=9b56348cc61393c84662e6d6dd78feae67773a36
curl -fsSL "https://codeload.github.com/rockchip-linux/mpp/tar.gz/$rev" -o "$D/mpp.tar.gz"
echo "a606079e982cca6d25a00fb3f6684f925b5944f30d88921bb9ab9f8482ee8c68  $D/mpp.tar.gz" | sha256sum -c -
tar xzf "$D/mpp.tar.gz" -C "$D/mpp" --strip-components=1
cmake -S "$D/mpp" -B "$D/build" -DCMAKE_SYSTEM_NAME=Linux -DCMAKE_SYSTEM_PROCESSOR=aarch64 \
    -DCMAKE_C_COMPILER=aarch64-linux-gnu-gcc -DCMAKE_CXX_COMPILER=aarch64-linux-gnu-g++ \
    -DBUILD_TEST=OFF -DCMAKE_BUILD_TYPE=Release
cmake --build "$D/build" --target rockchip_mpp_static -j2
aarch64-linux-gnu-g++ -std=c++17 -O2 -Wall -Wextra -Werror -I"$D/mpp/inc" \
    "$B/hardware.cpp" "$D/build/mpp/librockchip_mpp.a" \
    -static -pthread -ldl -s -o "$D/board/hardware"
```

### 3.2 运行与验收

同步包含 #45 的集成分支后，在仓库根目录用 `cargo xtask starry build --preset rock-4d` 构建并按板卡流程启动一次。将 `$D/board` 中的三个文件与各组的 `clip.h264`、`params` 放入板端临时目录，保留 `cases/<组名>/` 结构。记录内核提交、用户程序摘要、调度策略及频率条件。保持同一次启动、默认调度、独占解码器，避免其他任务影响全局计数。

在板端临时目录执行 [run.sh](run.sh)。默认每组依次跑软件和硬件。六组原始输出共 513,515,520 字节。空间有限时将通配符换成一个组目录，例如 `cases/1920x1080-ip`，逐组取回结果。1080p 默认每条路径写出 87,091,200 字节，单组需预留两份输出和解码工作内存。

```sh
set -eu
chmod +x software hardware
cat /proc/vdpu383
sh run.sh cases/* || { cat /proc/vdpu383; exit 1; }
cat /proc/vdpu383
```

将同一轮的 `sw.log`、`hw.log`、`sw.nv12` 和 `hw.nv12` 按组原样放回主机对应的素材目录。`hw.log` 的 `SW_LOG` 行记录该轮 `sw.log` 的 SHA-256，传输时须保留日志换行符。若只重跑了软件端，需在板上重新成对执行。主机完整验收使用 `--complete`，缺组或重复组均会失败。

```sh
python3 -B "$B/compare.py" --complete "$D"/cases/*
```

[compare.py](compare.py) 检查输入与输出 SHA-256、帧号、尺寸、时间采样和两阶段计数，随后逐帧比较 FFmpeg、软件与硬件的 NV12 字节。任何缺帧、额外数据或不同像素都会导致非零退出。完整回归成功时末行显示 `PASS 6 cases (SW+HW+FFmpeg)`。不带 `--complete` 可以单独诊断一组。

`COUNTERS` 记录各阶段前后 `submitted`、`completed`、`irq_handled`、`hw_errors`、`timeouts` 的差值。#45 在执行任务前累计提交数，在寄存器回读成功后累计完成数，只有中断处理函数确认的事件才计入中断数。提交和完成数必须等于该阶段帧数，错误和超时必须为零。整个默认矩阵应增加 168 次提交和 168 次完成。

中断数可以低于完成数。结合首次任务日志中的 `has_irq` 判断驱动是否启用了中断等待，保留实际差值，不能把轮询完成计为中断。若解码中途退出，当前阶段可能来不及写出 `COUNTERS`，保留前后两次 `/proc/vdpu383` 快照、程序标准错误和内核日志，用于区分未提交、回读失败与硬件超时。

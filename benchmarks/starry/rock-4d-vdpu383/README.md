# ROCK 4D 上的 H.264 解码基准与像素回归

在 ROCK 4D 的 ChenlongOS 上，OpenH264 和 Rockchip MPP 解码同一份 Annex B 码流。**六组共 168 帧的紧密 NV12 均与主机 FFmpeg 逐字节一致**。第 5 节记录了 [#45](https://github.com/MF-B/tgoskits/pull/45) 的 `648b2369c` 合并前实测，第 4 节保留早期接口对照。

[1080p NV12 输出路径对照](output/README.md)单独测量帧布局检查、DMA 同步和逐行复制，使用 #48 规定的码流和会话长度。下文的多分辨率数据不能直接用作该对照的基线。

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
(cd "$B" && python3 -B -m unittest -v test_compare test_counters)
g++ -std=c++17 -Wall -Wextra -Werror "$B/test_snapshot.cpp" -o "$D/test_snapshot"
"$D/test_snapshot"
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

[test_snapshot.cpp](test_snapshot.cpp) 直接测试板端使用的快照读取函数。[test_counters.py](test_counters.py) 另检查主机能否拒绝缺少字段、设备故障、DMA 缓冲区未释放、组间计数变化及日志与快照不符的结果。

## 3. ChenlongOS 实板验证

以下步骤依赖 #45 提供的 `/dev/mpp_service`、`/dev/dma_heap`、`/proc/device-tree/compatible` 和 `/proc/vdpu383`。合并后应同步 `rk3576/integration`，复核 `rock-4d` 预设中的 `vdpu383` 功能并复测。

[bench.h](bench.h) 在每阶段计时前、结束后按字段名读取 `/proc/vdpu383`。两版都要求 `available: true` 和五项非负计数。旧版 `6f018f89f` 只报告这六项。新版 `7931fee00` 增加 `faulted` 与 `retained_dma`，只有前者为 `false`、后者为 `0` 才能继续。重复、未知或不完整的字段均使程序非零退出。旧程序按行序读取，遇到新版第二行的 `faulted` 会在计时前退出，复测前需按下节重新编译。

### 3.1 构建用户程序

两端都使用 AArch64 静态链接。OpenH264 选用 Debian 的 2.6.0 开发包，硬件程序使用 [Rockchip MPP](https://github.com/rockchip-linux/mpp/tree/9b56348cc61393c84662e6d6dd78feae67773a36) 的用户态库。以下命令在主机执行，构建产物留在临时目录。

```sh
mkdir "$D/board" "$D/mpp"
cp "$B/run.sh" "$D/board/"
(cd "$B" && python3 -B -c 'from make_clip import CASES; print(*CASES, sep="\n")') >"$D/board/case-order"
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

同步包含 #45 的集成分支后，在仓库根目录用 `cargo xtask starry build --preset rock-4d` 构建并按板卡流程启动一次。将 `$D/board` 中的四个文件与各组的 `clip.h264`、`params` 放入板端临时目录，保留 `cases/<组名>/` 结构。记录内核提交、用户程序摘要、调度策略及频率条件。保持同一次启动、默认调度、独占解码器，避免其他任务影响全局计数。

在板端新目录执行 [run.sh](run.sh)。完整采集和回放共用 `make_clip.CASES` 顺序。按 320、1280、1920 的宽度依次处理，每种先 IDR 后 I/P，每组先软件后硬件。脚本将每组退出码、日志、输入摘要及整轮和各组的 14 份快照保存到 `results/`。六组原始输出共 513,515,520 字节。单组诊断可以执行 `sh run.sh cases/1920x1080-ip`。1080p 默认每条路径写出 87,091,200 字节，单组需预留两份输出和解码工作内存。

```sh
set -eu
chmod +x software hardware
sh run.sh --matrix
```

将板端的 `results/` 原样取回至主机的 `$D/results`。再将同一轮的 `sw.log`、`hw.log`、`sw.nv12` 和 `hw.nv12` 按组原样放回主机对应的素材目录。`hw.log` 的 `SW_LOG` 行记录该轮 `sw.log` 的 SHA-256，传输时须保留日志换行符。若只重跑了软件端，需在板上重新成对执行。主机完整验收使用 `--complete`，缺组或重复组均会失败。

```sh
set -eu
RESULTS="$D/results"
set --
while IFS= read -r name; do
    set -- "$@" "$D/cases/$name"
done <"$D/board/case-order"
python3 -B "$B/compare.py" --complete "$@" >"$D/summary.txt"
cat "$D/summary.txt" >>"$RESULTS/verification.txt"
cat "$D/summary.txt"
```

[compare.py](compare.py) 检查输入与输出 SHA-256、帧号、尺寸、时间采样和两阶段计数，随后逐帧比较 FFmpeg、软件与硬件的 NV12 字节。任何缺帧、额外数据或不同像素都会导致非零退出。完整回归成功时末行显示 `PASS 6 cases (SW+HW+FFmpeg)`。不带 `--complete` 可以单独诊断一组。

`COUNTERS` 记录各阶段前后 `submitted`、`completed`、`irq_handled`、`hw_errors`、`timeouts` 的差值。#45 在执行任务前累计提交数，在寄存器回读成功后累计完成数，只有中断处理函数确认的事件才计入中断数。提交和完成数必须等于该阶段帧数，错误和超时必须为零。整个默认矩阵应增加 168 次提交和 168 次完成。

中断数可以低于完成数。结合首次任务日志中的 `has_irq` 判断驱动是否启用了中断等待，保留实际差值，不能把轮询完成计为中断。若解码中途退出，当前阶段可能来不及写出 `COUNTERS`，保留前后两次 `/proc/vdpu383` 快照、程序标准错误和内核日志，用于区分未提交、回读失败与硬件超时。

## 4. 合并前实测

2026 年 12 月 15 日在同一台 RK3576、同一次 ChenlongOS 启动中依次执行六组。共 24 帧预热、144 帧正式测量，所有帧均参加像素校验。程序没有设置 CPU 亲和性或调度优先级，本轮未单独采样 CPU 和 VDPU 频率。

### 4.1 运行环境

内核基于 `rk3576/integration` 的 `4cfe86690`，临时组合 #9、#11、#41、#43、#45 及本地修改。VDPU383 和 MPP 内核接口来自 #45 的 `6f018f89f`。本地组合快照提交为 `bf69c9c04d816bcbca5acb6dece8cde38bb12788`，源码树为 `19a5302ef23d701827d9319345922b98763c6025`。两者仅用于标识这次本地构建，未发布为集成分支提交。镜像 SHA-256 为 `57bdd742d3b765fd5dc15830af86844209ef6fab1c5400dbab1e6314857340cd`。

本节数据使用本分支 `a8aa10709` 的用户程序和生成器，记录保存于 `abd1d93c0`。这次实测只采集到六个字段，无法追溯当时的 `faulted` 或 `retained_dma`。板端使用第 3 节的 OpenH264 2.6.0 和 MPP 版本，主机使用 FFmpeg 7.1.6。板端包装脚本逐组调用 `run.sh`，在每组两条路径的计时结束后无损压缩输出。包装和压缩工具只用于回收数据，在[输入清单](results/inputs.sha256)中分别记作 `run9.sh` 和 `pack9`。

### 4.2 正式测量

每行对应 24 帧。带斜线的单元格依次为 OpenH264 和 MPP 的结果。平均耗时与 P95 为每帧解码加复制时间，进程 CPU 为整个正式阶段总值。[完整报告](results/verification.txt) 另列每组预热和正式测量的解码、复制、文件写入总耗时及硬件计数。

| 码流 | 平均 ms/帧 | P95 ms | 吞吐量 fps | 进程 CPU ms | 加速比 |
| --- | ---: | ---: | ---: | ---: | ---: |
| [320 × 192 全 IDR](results/320x192-idr/) | 1.301 / 0.617 | 1.341 / 0.742 | 768.66 / 1621.85 | 31.289 / 14.019 | 2.110× |
| [320 × 192 I/P](results/320x192-ip/) | 0.720 / 0.547 | 0.831 / 0.655 | 1389.14 / 1829.31 | 17.343 / 12.584 | 1.317× |
| [1280 × 720 全 IDR](results/1280x720-idr/) | 14.607 / 3.122 | 14.720 / 3.146 | 68.46 / 320.31 | 350.693 / 59.675 | 4.679× |
| [1280 × 720 I/P](results/1280x720-ip/) | 9.427 / 3.023 | 9.513 / 3.053 | 106.07 / 330.83 | 226.383 / 59.287 | 3.119× |
| [1920 × 1080 全 IDR](results/1920x1080-idr/) | 31.624 / 6.440 | 31.981 / 6.487 | 31.62 / 155.27 | 759.097 / 119.702 | 4.910× |
| [1920 × 1080 I/P](results/1920x1080-ip/) | 19.813 / 6.264 | 20.032 / 6.353 | 50.47 / 159.65 | 475.633 / 119.319 | 3.163× |

以 1080p 全 IDR 为例，MPP 解码共 47.637 ms，整理紧密 NV12 用时 106.931 ms，另有 517.460 ms 文件写入。一次短片测得的加速比只适用于第 1.2 节的计时范围，不能据此推断包含存储开销的持续播放性能。

### 4.3 硬件计数

[控制台摘录](results/console.txt) 保留设备探测、中断注册、首任务、各组起止和计数快照，去除了终端颜色和无关启动行。首任务报告 `has_irq=true`。提交与完成计数均从 0 增至 168，中断从 1 增至 169。三个增量均为 168，逐组与两阶段的 `COUNTERS` 相符，硬件错误和超时均为零。

MPP 启动时提示客户端 13、16 和 20 的驱动未就绪，源码归档构建也没有写入版本控制信息。上述消息已保留在完整报告中。此次 H.264 使用的 RKVDEC 客户端为 9，六组进程均返回 0。

### 4.4 离线复核

每组目录中保留了原始的 `sw.log`、`hw.log`。板端回收归档为 38,534,656 字节，SHA-256 为 `af9849184c85de6a23e92a3dc51506c964088553d1a8eb08c0f1cb11f6871e41`。主机已从归档解压两套 NV12 并逐帧比较。仓库只保存文本证据，未包含回收归档、原始像素或可执行文件。

在仓库根目录执行 [replay.py](replay.py) 可验证软件与硬件日志配对、帧序、分辨率、计数、输入与输出摘要，并重算两阶段统计。最后两条命令还会重新生成六组码流，用 FFmpeg 检查解码结果的 SHA-256。

```sh
set -eu
B=benchmarks/starry/rock-4d-vdpu383
python3 -B "$B/replay.py"
D=$(mktemp -d)
python3 -B "$B/make_clip.py" "$D/cases"
python3 -B "$B/replay.py" --cases "$D/cases"
```

若再生成的码流摘要不符，先核对 FFmpeg 与 libx264 版本。离线复核能检查存档统计和整段像素摘要。重新进行板端逐帧字节比对需按第 3 节采集完整输出。

### 4.5 新版接口的离线复核

将每轮文本结果单独保存。复核新版接口时，在原有 `inputs.sha256`、`verification.txt` 和各组日志之外，另存整轮和每组的 `before`、`after` 文件，共 14 份原始 `/proc/vdpu383` 快照。采集顺序依次为 320 × 192、1280 × 720、1920 × 1080，每种分辨率先全 IDR，再 I/P。每组预热 4 帧、正式 24 帧。每份快照与对应日志保存在同一组目录，整轮快照放在结果目录根部。

```sh
python3 -B "$B/replay.py" --results "$RESULTS" --cases "$D/cases" --require-health
```

其中 `RESULTS` 指向这次复测的文本结果目录。回放逐组检查 `verification.txt` 中的退出记录，每组仅允许一条，退出码须为 0，顺序须与 `CASES` 一致。[counters.py](counters.py) 逐组核对阶段增量，组间计数必须连续。指定 `--require-health` 后，缺少任一快照或健康字段都会使复核失败。第 4.4 节的历史归档只含控制台摘录，仍可使用默认模式复核原日志。

## 5. 更新驱动后的合并前实测

2026-12-16 在 ROCK 4D 上复测 [#45 的 648b2369c](https://github.com/MF-B/tgoskits/commit/648b2369c4ee681472dcf6b57adf718e9ae704f3)。该版本已同步 `rk3576/integration` 的 `be1c57592`。基准程序对应 `f0e7e9a24`，输入与[上一轮实测](https://github.com/DOUSHABAOLIDHONGDOU/tgoskits/tree/f0e7e9a249f718c9f20a5359a09005f7f835e896/benchmarks/starry/rock-4d-vdpu383/results-7931fee00)相同。

在独立构建目录运行 `CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_OPT_LEVEL=1 cargo xtask starry build --preset rock-4d`，确认启用了 `vdpu383`。内核从串口载入内存，CRC32 为 `9fb05d83`。同一次启动内使用默认调度，未手动调整频率，素材与原始输出均在 `/tmp` 内存文件系统中。

| 核对对象 | SHA-256 |
| --- | --- |
| 内核 | `d91017d1b624acc9fe2041d4d425c67b68e7c61ee0ece368330eb2b4b1ea75d8` |
| 输入归档 | `ea58e02a3446e22909dd4ab63efb1b3b7ad1cb1cf64c37ea1ef1ee587481f808` |
| 板端输出归档 | `5638d5acf740ace6570806d0f4e53cea64a12b830c6b08b4e2910f008ba76eb3` |

每组预热 4 帧，正式测量 24 帧。下表给出正式阶段的平均延迟和 P95，单位为毫秒，含解码与复制。两个阶段的吞吐量、进程 CPU 时间、解码、复制和文件写入用时见[核验表](results-648b2369c/verification.txt)。

| 码流 | 软解平均 | 软解 P95 | 硬解平均 | 硬解 P95 | 加速比 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 320x192-idr | 1.265 | 1.307 | 0.656 | 0.744 | 1.929× |
| 320x192-ip | 0.736 | 0.845 | 0.583 | 0.663 | 1.263× |
| 1280x720-idr | 14.713 | 14.830 | 3.174 | 3.256 | 4.635× |
| 1280x720-ip | 9.221 | 9.240 | 2.963 | 2.977 | 3.112× |
| 1920x1080-idr | 31.461 | 31.639 | 6.389 | 6.558 | 4.924× |
| 1920x1080-ip | 19.978 | 20.310 | 6.164 | 6.248 | 3.241× |

三条路径的 168 帧 NV12 输出均逐字节一致。14 份快照显示硬件提交、完成和中断处理各增加 168，硬件错误和超时均为 0，`faulted=false`，`retained_dma=0`。中断计数从 1 开始，以增量为准。

将 `RESULTS` 设为 `$B/results-648b2369c`，按第 4.5 节复核[输入清单](results-648b2369c/inputs.sha256)、逐帧日志、计数和 FFmpeg 摘要。完整 NV12 归档保留在本地。#45 合并后仍需在集成提交上复测。

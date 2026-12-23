# ROCK 4D 上的 1080p NV12 输出对照

[议题 #48](https://github.com/MF-B/tgoskits/issues/48) 要求在同一块 ROCK 4D 上比较 H.264 解码后的紧密 NV12 输出。两组都用 MPP 的 `MPP_BUFFER_TYPE_EXT_DMA` 外部帧组，每次提交一个访问单元，取到对应帧后再提交下一帧。输入码流、用户程序、输出大小、计时点和校验方式相同。

| 版本 | 内核 | 输出帧的分配节点 |
| --- | --- | --- |
| `baseline` | [#45 合并提交](https://github.com/MF-B/tgoskits/commit/b9842a70aae746a5dc7c9de67518982348ba8faa) | `/dev/dma_heap/system` |
| `cached` | 同一提交加本次内核改动 | `/dev/dma_heap/vdpu383-frame` |

原有堆采用一致性分配和非缓存映射。新堆只在启用 `vdpu383` 时注册，分配整页独占的 DMA32 连续内存，允许 CPU 以普通缓存属性映射。分配时先清理清零产生的脏行。设备写完后，应用持有 MPP 帧，先发出 `DMA_BUF_IOCTL_SYNC(START | READ)` 使缓存失效，复制结束后发出 `END | READ`，再释放帧。CPU 写入则必须在 `END | WRITE` 时清理缓存。同步操作不负责等待解码完成，调用方必须避免设备写入与 CPU 访问重叠。已有堆和其他设备的导入路径保持原行为。

## 1. 准备两版内核

从包含本改动的功能分支根目录执行。下面用 `a3f816b` 作为此次开发的集成起点。如后续变基，改为功能分支与集成分支的实际分叉点。先检查导出的补丁只包含本次的内核改动，避免把其他驱动更新带入对照。新建两个独立工作树，给两者使用同一工具链、固件和设备树。构建环境参见[固件说明](../../../../drivers/net/aic8800/firmware/README.md)。

```sh
set -eu
B="$PWD/benchmarks/starry/rock-4d-vdpu383"
D=$(mktemp -d)
base=b9842a70aae746a5dc7c9de67518982348ba8faa
git diff --binary a3f816b160d949787fbf3b9483063441b48c69a1...HEAD -- os/StarryOS/kernel > "$D/issue48.patch"
git apply --stat "$D/issue48.patch"
for mode in baseline cached; do
    git worktree add --detach "$D/$mode" "$base"
    if [ "$mode" = cached ]; then
        git -C "$D/$mode" apply --check "$D/issue48.patch"
        git -C "$D/$mode" apply "$D/issue48.patch"
    fi
    (cd "$D/$mode" && CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_OPT_LEVEL=1 \
        cargo xtask starry build --preset rock-4d)
    cp "$D/$mode/target/aarch64-unknown-none-softfloat/release/starryos.bin" "$D/$mode.bin"
done
sha256sum "$D/issue48.patch" "$D/"*.bin
```

上面的路径假定使用默认的 Cargo 目标目录。当前基准依赖 [#37 的公共代码](../bench.h)，应从功能分支构建用户程序。`b9842a70` 尚未包含这套基准。

## 2. 准备素材和程序

在同一 Linux 终端中继续。需要 Python 3.11 及以上版本、带 libx264 的 FFmpeg、ffprobe、CMake、curl、GNU AArch64 C/C++ 交叉工具链和静态库。将 `source` 设为 [Crowd Run 1080p50](https://media.xiph.org/video/derf/y4m/crowd_run_1080p50.y4m) 的本地路径。可使用保留 Y4M 文件头和前 100 个完整帧的文件。只生成一次，将整个 `job` 目录复用于两版内核。

```sh
source=/path/to/crowd_run_1080p50.y4m
python3 -B "$B/output/prepare.py" "$source" "$D/job"
rev=9b56348cc61393c84662e6d6dd78feae67773a36
mkdir "$D/mpp"
curl -fsSL "https://codeload.github.com/rockchip-linux/mpp/tar.gz/$rev" -o "$D/mpp.tar.gz"
echo "a606079e982cca6d25a00fb3f6684f925b5944f30d88921bb9ab9f8482ee8c68  $D/mpp.tar.gz" | sha256sum -c -
tar xzf "$D/mpp.tar.gz" -C "$D/mpp" --strip-components=1
cmake -S "$D/mpp" -B "$D/build" -DCMAKE_SYSTEM_NAME=Linux -DCMAKE_SYSTEM_PROCESSOR=aarch64 \
    -DCMAKE_C_COMPILER=aarch64-linux-gnu-gcc -DCMAKE_CXX_COMPILER=aarch64-linux-gnu-g++ \
    -DBUILD_TEST=OFF -DCMAKE_BUILD_TYPE=Release
cmake --build "$D/build" --target rockchip_mpp_static -j2
aarch64-linux-gnu-g++ -std=c++17 -O2 -Wall -Wextra -Werror -I"$D/mpp/inc" \
    "$B/output/output.cpp" "$D/build/mpp/librockchip_mpp.a" -static -pthread -ldl -s -o "$D/job/output"
cp "$B/output/capture.sh" "$D/job/"
(cd "$D/job" && sha256sum -c inputs.sha256 && sha256sum output)
(cd "$B/output" && python3 -B -m unittest -v test_report)
```

[prepare.py](prepare.py) 生成 25 fps、8 位 4:2:0 的两份 Annex B 裸流，每份 48 帧。它核对帧类型、关键帧位置和访问单元数，用 FFmpeg 解码生成 NV12 参考文件。`inputs.json` 保存源文件摘要、工具版本和帧序，`inputs.sha256` 保存两份码流和两份参考文件的摘要。下面是本次使用 FFmpeg `03175b587c` 和前 100 帧得到的值。重新编码可能因工具版本而产生差异，两版测试必须使用逐字节相同的输入。

| 文件 | SHA-256 |
| --- | --- |
| 100 帧 Y4M | `bc193766ebe5a7f55fdaf3b4467bc116d29de48aaabe005c3933379d46abe2a8` |
| 1080-ip.h264 | `1c9b5b0fa9a6ce753a179e119e768c79cd9be7b345bccc63f600732844829427` |
| 1080-idr.h264 | `f79e3e708b18fa702b71b1e35fc990082db9e989730758cb89818c3cd4204eb3` |
| 1080-ip.nv12 | `bbadde10642b9b14cc82c51171e2808798f98af05c986b92b61ed1aa72558277` |
| 1080-idr.nv12 | `8296f03630e9fdec6221e3323dc15b0de4fbaaeaa6608fca4c402226d30d047e` |

## 3. 实板采集

保持同板、同电源、相同散热条件和默认调频策略，独占 VDPU383。将 `job` 放在板端可执行的文件系统中，保证 `output` 有执行权限，准备一个可持久保存结果的父目录。分别启动两版内核，在 `job` 目录执行相应的一行。两个结果目录必须事先不存在。

```sh
# On the baseline kernel
sh capture.sh baseline /results/baseline
# After rebooting with the patched kernel
sh capture.sh cached /results/cached
```

[capture.sh](capture.sh) 先检查摘要和堆操作，再依次固定 CPU 0、固定 CPU 4、使用默认调度，每种调度依次运行 I/P 和全 IDR。每组重新创建和销毁 3 次解码会话，每个会话连续运行 5 轮。第 0 轮预热，后 4 轮共 192 帧计入统计。每版共解码并校验 4,320 帧，其中 3,456 帧计时。出现 `OUTPUT_CAPTURE_COMPLETE` 后保存完整结果目录及内核、设备树和构建记录。

[output.cpp](output.cpp) 在计时外核对 FFmpeg 的每个字节。每帧检查时间戳、尺寸、格式和缓冲区边界，确认文件描述符属于所选堆。按实际水平步幅复制每行 1,920 字节，UV 平面从水平步幅与垂直步幅的乘积处开始，每帧输出 3,110,400 字节。首个像素差异会记录帧号、字节偏移和实际值、期望值。

## 4. 校验和解释结果

将两份结果目录取回主机，保留原始日志。假设它们位于 `$D/results` 下，运行下列命令。

```sh
python3 -B "$B/output/report.py" "$D/results/baseline" "$D/results/cached" "$D/report"
```

[report.py](report.py) 核验摘要、固定核心、会话边界、帧序、像素、步幅、帧池回收和描述符数。每个会话的提交和完成均须增加 240，硬件错误和超时不得增加。每组前后的 `/proc/vdpu383` 快照必须与日志吻合，且 `available=true`、`faulted=false`、`retained_dma=0`。结果保存在 `comparison.md` 和 `rounds.csv`。返回码 2 表示中断计数偏少、复制或进程 CPU 时间未在三对会话中均下降，或总耗时、P95 的中位数增加，应复查原始记录。校验异常时不能据此给出性能结论。

逐帧日志时间单位为纳秒。`submit`、`wait` 和 `release` 分别对应提交、取帧等待和释放。`copy` 为 `layout + start + rows + end`，即检查帧布局及取得映射、开始 CPU 访问、逐行复制、结束 CPU 访问。总耗时为七段之和。进程 CPU 时间按轮读取 `CLOCK_PROCESS_CPUTIME_ID`，再除以帧数。像素比较和文件写入均在计时区间以外。P95 取排序后第 ⌈0.95 × n⌉ 个值，吞吐量取平均总耗时的倒数。报告中的汇总值为三个会话的中位数。各轮核心来自调用线程在每帧起止时的采样，频率仅在组前后读取。`unavailable` 表示无法从系统读取，不能据此断定频率恒定。

每组最后另用相同步幅、相同图像和相同逐行复制函数交替读取普通内存与 CPU 填充的 DMA 缓冲区，记录 12 次，去掉前 2 次后取中位数。该对照用于区分读内存与同步开销。实际设备写入后的缓存一致性和端到端收益必须依据实板解码结果判断。`--probe` 只验证分配、同步和 MPP 导入，`--selftest ip` 和 `--selftest idr` 只验证带填充的画面复制。

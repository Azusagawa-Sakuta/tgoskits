# ROCK 4D UVC 首帧对照

上层 USB 接口使用 [PR #8](https://github.com/MF-B/tgoskits/pull/8) 的时钟支持。这里验证 Suyin `1e45:8022` 在 640 × 480 下交付的实际画面。

## 采集与复核

板端与 Linux 对照工具共用 [JPEG 检查](jpeg_check.h)。`verify.py --images` 也通过 TurboJPEG 读取实际尺寸并完整解码，三处均使用 `TJFLAG_STOPONWARNING`。尺寸不符、扫描数据不完整或解码出现警告时，采集端不写出该帧，复核端在统计像素差之前返回错误。

在本目录执行以下命令。交叉编译依赖 aarch64-linux-gnu-gcc、仓库内的 ARM64 TurboJPEG 静态库、libusb1-sys 0.7.0 和 norm-uvc-src 0.3.0-nc 源码。可分别用 JPEG_DIR、US、UV 指定依赖目录。Linux 主机复核图片需要 `libturbojpeg.so.0` 和 NumPy，编译对照工具和运行测试还需 TurboJPEG 开发包及 Pillow。

```sh
bash build.sh arm64
bash build.sh linux
gcc -O2 -Wall -Wextra -Werror v4l2.c -o v4l2 -lturbojpeg
python3 -B test_frames.py
```

将 snap-arm64 传到 ChenlongOS，赋予执行权限。相机接在 USB 3.0 组上层口，第一张拍桌面，第二张让白纸覆盖大半画面。保持第二个场景，用同一台相机在 Linux 采集第三张。请先核实 V4L2 节点。

```sh
# ChenlongOS
./snap-arm64 1e45 8022 640 480 30 first.jpg
./snap-arm64 1e45 8022 640 480 30 changed.jpg
# Linux
./v4l2 /dev/video0 linux1.jpg
```

仅运行 `python3 -B verify.py` 可检查[归档](verify.txt)的结构、哈希唯一性、计数和比例。持有当时三张原图时按顺序传入本地路径。程序会重新计算每张图的字节数、SHA-256、解码尺寸、两组像素平均绝对差和变化比例，逐项与归档比对。新拍图像应另行归档，不能与旧图哈希混用。原始室内照片不上传。

```sh
python3 -B verify.py --images first.jpg changed.jpg linux1.jpg
```

## 结果与反例

原始两次板端开流至首帧分别为 74、46 ms。重新读取三张留存原图后，所有指标均与归档一致。按每像素 RGB 三通道平均绝对差大于 20 统计，换景变化率为 67.25%，与同场景 Linux 对照的变化率为 0.95%。本组要求换景超过 50%，同场景低于 5%。

2026-12-15 使用新工具在 ROCK 4D 上复测一次，序号 1，11548 字节，解码为 640 × 480，从开流到验证完成 89 ms。该次独立取帧不替换上面的三张原图。

旧检查接受了只有起止标记的四字节输入、伪造结束标志的半张图片及 320 × 240 图片。回归测试覆盖有效 JPEG、仅有标记、损坏、两种截断、错误尺寸、重复换景图及归档哈希和差异值被改写。

测试将合成的 640 × 480 JPEG 截去后一半，补回 `FF D9`，按 Pillow 宽松解码的结果重算归档。即使字节数、SHA-256 和像素统计全部匹配，`verify.py --images` 也必须报告 JPEG 扫描数据损坏并以非零状态退出。

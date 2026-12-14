# ROCK 4D UVC 首帧对照

USB 枚举成功不能保证相机已交付可解码的新图像。需要对同一只 UVC 摄像头保留板端首帧和 Linux 对照，排除重复帧或静态缓存。

## 1. 验证结果

实测使用 RK3576 上的 ChenlongOS。以下记录采自当时的板端环境，离线程序只读取归档文件。

### 1.1 实测记录

两张实板图像和一张 Linux 图像均为 640 × 480。换景前后 67.25% 的像素平均绝对差大于 20，同场景与 Linux 对照为 0.95%。本次记录仅覆盖该相机和分辨率。

### 1.2 离线复核

进入本目录执行 `python3 -B verify.py`，可核对[实测数据](verify.txt)。记录按 RGB 三通道平均绝对差大于 20 统计变化率。复核脚本检查三张图的摘要、分辨率、像素总数和比率。原始室内图像未公开，无法直接由摘要重算像素差。

## 2. 实板复现

在启用 USB Host 的实板上用 libusb 与 UVC 采集工具保存 MJPEG 首帧。换景后再次采集，用 Linux V4L2 作对照，记录尺寸、摘要和像素差。改动范围限于复测工具与证据。

### 2.1 环境准备

本次复测依赖 Pnofd 的 [USB 时钟支持](https://github.com/MF-B/tgoskits/pull/8)。将 Suyin `1e45:8022` 接到 USB 3.0 组上层口。主机用 `bash build.sh arm64`，依赖 aarch64-linux-musl-gcc、libusb1-sys 0.7.0 和 norm-uvc-src 0.3.0-nc 的源码。可用 US、UV 指定两个 crate 根目录。

### 2.2 操作步骤

将 `snap-arm64` 传到板端并命名为 `snap`。执行 `./snap 1e45 8022 640 480 30 first.jpg`，换景后改用 `changed.jpg`。两次开流至首帧为 74 和 46 ms。Linux 主机对照使用 `gcc -O2 v4l2.c -o v4l2`，确认同一摄像头的设备节点后执行 `./v4l2 /dev/video0 linux1.jpg`。

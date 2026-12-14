# ROCK 4D NPU 负载调频调压

ROCK 4D 的 NPU 与其他负载共用电源轨。需要根据该板有效工作点和实际负载自动切换频率与电压，且推理结果须保持一致。

## 1. 验证结果

实测使用 RK3576 上的 ChenlongOS。以下记录采自当时的板端环境，离线程序只读取归档文件。

### 1.1 实测记录

两批共八轮调档，240/240 帧一致。无效请求返回 -22，读回档位保持不变，后续推理及 840 帧并发回归通过。此结果针对本板的工作点。

### 1.2 离线复核

进入本目录执行 `python3 -B verify.py`，可核对[实测数据](transitions.txt)。按日志顺序检查供电与时钟读回、无效档位拒绝和每帧结果。并发回归记录来自实测集成内核。调档仅适用于经过板级校验的工作点。

## 2. 实板复现

按本板配置选择 700 MHz / 775 mV 和 800 MHz / 800 mV 两档。升档先升压再提频，降档先降频再降压。检查共享供电约束并拒绝不支持的档位。

### 2.1 环境准备

使用本板 RKNN 2.3.2，编译时提供匹配的 `rknn_api.h`。A 使用原卡 `/opt/rk3576-npu-demo` 下的测试模型、input.ppm 和 librknnrt.so。B 使用 [RK3576 MobileNet V1](https://github.com/airockchip/rknn-toolkit2/blob/42aa1d426c0a9e0869b6374edba009f7208a1926/rknpu2/examples/rknn_api_demo/model/RK3576/mobilenet_v1.rknn)，在工作目录命名为 mobile.rknn。A 与 B 每帧核对 3,588,000 和 2,002 字节。 负载生成器使用固定版本的 [bench.c](https://github.com/DOUSHABAOLIDHONGDOU/tgoskits/blob/47a1a6efe8bde9bc16f19caf88bf4433304124cb/benchmarks/starry/rock-4d-validation/task7/bench.c)。在同一目录运行 `aarch64-linux-gnu-gcc -O2 -std=gnu11 -rdynamic -I"$RKNN_INCLUDE" bench.c -ldl -o bench`，再分别执行 `aarch64-linux-gnu-gcc -O2 opp.c -o opp` 与 `aarch64-linux-gnu-gcc -O2 guard.c -o guard`。

### 2.2 操作步骤

在板端独立目录中设置 `LD_LIBRARY_PATH=/opt/rk3576-npu-demo:/opt/ros2-loopback/lib` 并导出，运行 `./bench A 1 1 refa - 0 1` 和 `./bench B 2 1 refb - 0 1` 生成对照。仅在支持该策略的 ROCK 4D 上使用 opp。先用 `./opp get` 记录固定 800 MHz / 800 mV，运行 `./bench A 1 30 base - 0 0`。执行 `./opp start` 后等待空闲降至 700 MHz / 775 mV。每轮用不同标签运行 30 帧，同时记录执行前、执行中、空闲后的 `./opp get` 与内核日志。升档先升压，降档先降频。三轮后在空闲时执行 `./opp invalid`，确认返回 -22 且两次读数一致，再跑 recovery。两批实测各四轮。`guard` 是权限探针，会在自身进程内降低 UID。上述档位以本板实际供电和驱动校验为前提。

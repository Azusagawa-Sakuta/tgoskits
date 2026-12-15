# ROCK 4D NPU 负载调频调压

本分支为通过板级校验的 RK3576 增加两档共享供电控制，保留未启用策略时的固定频率。调度由 #43 负责。**合并后的固定频率与动态调频实板对照仍待执行**。本目录原有文本来自旧版设备锁环境，执行 `python3 -B verify.py` 只复核历史数据。

## 1. 调频策略

`rock4d.rs` 继续核对设备树、OTP、SRAM 读裕量和 RK806 供电条件。只有符合要求的板卡会注册独立的 `rock4d::Power` 控制端点。直接写电压被拒绝，修改频率需要 `CAP_SYS_RAWIO`。

### 1.1 负载采样

`power::Meter` 在任务开始、结束和采样边界更新各核心的忙时。跨窗口的任务按窗口分摊，在途任务无需等到完成才反映负载。短锁只保护计量字段。独立的 `POWER_CONTROL` 只协调电源操作，提交、GEM 和最后关闭不获取它。

每 100 ms 采样一次，以实际窗口长度为分母。任一核心忙时占比达到 10% 即请求升档，两个核心连续三个窗口都空闲才请求降档。按最忙核心决策，避免把异核重叠时长相加。两个档位均须满足共享电源轨要求。升档先把电压从 775 mV 提到 800 mV，确认后再把时钟从 700 MHz 提到 800 MHz。降档顺序相反，每步均读回时钟、电压和板级约束。

### 1.2 线程与恢复

`Governor::request` 先校验档位并成功创建线程，再写硬件、提交新采样窗口。线程创建或发布失败时保留原频率、电压和策略。线程独占 `GovernorWorker`，控制器只保留弱引用。线程提前退出后可重新申请。轮询失败先撤销旧登记，旧线程不会误操作新策略。读回异常时暂停新提交，重新启用前须读到已知安全状态，硬件进入 `Quarantined` 后不得重新启用。

`power.rs` 的主机测试覆盖跨窗口满载、异核重叠、三窗口空闲、线程创建失败、异常退出、旧线程失效和重新启用。使用 `cargo xtask test --since 62ecd8516` 时核对 `ax-driver` 的 `host-test+rknpu` 组合。主机测试不能证明实际时钟切换或内核调度时序。

### 1.3 调度集成

当前基线只有同步提交接口，计量采用实际解析后的核心掩码。待 #43 合并后同步 `rk3576/integration`，在 `RknpuRuntime::submit_measured` 取得 `CoreLease` 后用 `acquired_mask` 开始计量，先结束计量再归还核心。排队时间不计入负载，准入、故障隔离和回收沿用 #43。确认新版本的 `telemetry_snapshot` 是否已包含在途区间，再决定能否直接复用。该分支没有合并前置调度实现。

## 2. 实板对照

同一启动中先测默认固定档，再启用调频。使用专用空闲板卡，确认没有其他服务提前修改 NPU 档位。为避免沿用旧参考，脚本只接受新输出目录。

### 2.1 构建与环境

负载工具采用任务 7 提交 `d93f11889` 的 `bench.c`、`gem.h` 与 RKNN 2.3.2 头文件。在存放工具源码和本目录 C 文件的主机目录编译。

```sh
aarch64-linux-gnu-gcc -O2 -std=gnu11 -rdynamic -I"$RKNN_INCLUDE" bench.c -ldl -pthread -o bench
aarch64-linux-gnu-gcc -O2 -std=gnu11 opp.c -o opp
aarch64-linux-gnu-gcc -O2 -std=gnu11 guard.c -o guard
```

板端将三个程序、`compare.sh` 和 [RK3576 MobileNet V1](https://github.com/airockchip/rknn-toolkit2/blob/42aa1d426c0a9e0869b6374edba009f7208a1926/rknpu2/examples/rknn_api_demo/model/RK3576/mobilenet_v1.rknn) 放在同一目录，模型命名为 `mobile.rknn`。A 使用 `/opt/rk3576-npu-demo/tennis-rk3576-heads-fp16.rknn`，两个模型共用该目录的 `input.ppm` 和 `librknnrt.so`。

### 2.2 采集与核对

板端运行 `sh compare.sh trial-01` 并保留控制台与内核日志。固定和动态两组分别让 A、B 绑定核心掩码 1、2 并发运行 60 秒。每帧对照同一组单跑参考，检查运行前后文件摘要。固定组应全程为 800 MHz / 800 mV。动态组应从空闲低档升至高档，停止推理后回到低档。脚本还检查无效频率、直接写电压和降权后的频率请求被拒绝。

复制结果目录回主机，运行 `python3 -B verify.py trial-01`，核对三次负载期读数均在两个进程的测量区间内，记录各模型帧数、吞吐量、P95 和读回值。另核对内核 `rknpu opp write`、`rknpu opp readback` 顺序与工作点，保留内核提交、板卡信息和 `inputs.sha256`。两个进程的测量窗口重叠不能单独证明异核硬件并行。

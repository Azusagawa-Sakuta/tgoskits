# ROCK 4D NPU 负载调频调压

本分支为通过板级校验的 RK3576 增加两档共享供电控制，保留未启用策略时的固定频率。已同步包含 #43、#35、#47 和 #51 的集成提交 `4d954c589`。[本轮实板记录](board-a/README.md#5-供电恢复与共同采集时间复测)覆盖固定与动态两组各至少 60 秒的共同区间、拒绝请求后的恢复、三轮单核升降档，以及同核和异核对照。执行 `python3 -B verify.py` 只复核旧版设备锁环境的历史数据。

## 1. 调频策略

`rock4d.rs` 继续核对设备树、OTP、SRAM 读裕量和 RK806 供电条件。只有符合要求的板卡会注册独立的 `rock4d::Power` 控制端点。未注册时保留固定频率推理，`GetFreq` 和 `GetVolt` 返回 `EOPNOTSUPP`。直接写电压被拒绝，修改频率需要 `CAP_SYS_RAWIO`。

### 1.1 负载采样

`power::Meter` 在任务开始、结束和采样边界更新各核心的忙时。跨窗口的任务按窗口分摊，在途任务无需等到完成才反映负载。短锁只保护计量字段。独立的 `POWER_CONTROL` 只协调电源操作，提交、GEM 和最后关闭不获取它。

每 100 ms 采样一次，以实际窗口长度为分母。任一核心忙时占比达到 10% 即请求升档，两个核心连续三个窗口都空闲才请求降档。按最忙核心决策，避免把异核重叠时长相加。两个档位均须满足共享电源轨要求。升档先把电压从 775 mV 提到 800 mV，确认后再把时钟从 700 MHz 提到 800 MHz。降档顺序相反，每步均读回时钟、电压和板级约束。

### 1.2 线程与恢复

`Governor::request` 先校验档位并成功创建线程，再写硬件、提交新采样窗口。线程运行期间再次请求频率，保留当前窗口的起点和累计忙时。线程创建或发布失败时保留原频率、电压和策略。线程独占 `GovernorWorker`，控制器只保留弱引用。线程提前退出后可重新申请。轮询失败先撤销旧登记，旧线程不会误操作新策略。

切换档位前，如果首次读取 RK806 寄存器遇到 I²C 传输错误，调频器复查设备隔离状态后只重读一次。写操作和写后校验均不重试。隔离不能撤销已经放行的硬件操作。发现隔离时停止后续步骤，不再启用调频。切换失败时暂停新提交，重启时先核对当前频压。若已达到目标档则无需重复写入，若处于 700 MHz / 800 mV 安全中间档则只完成所需的下一步。

`power.rs` 的主机测试覆盖跨窗口满载、重复请求、异核重叠、三窗口空闲、线程创建失败、异常退出、旧线程失效和重新启用。升降档均注入第二步写入失败、最终读回失败以及任一步读回期间的隔离。运行 `cargo xtask test --since a3f816b16`，检查 `ax-driver` 的 `host-test+rknpu` 和 `starry-kernel` 的 `rknpu` 两组结果。后者覆盖 `card1` 错误码映射。实际时钟切换与调度时序仍需实板验证。

### 1.3 调度集成

调度器为排队项和已预约的核心记录故障代次。调频失败进入暂停状态时递增代次。暂停期间的请求、恢复后仍在排队的旧请求均返回 `EIO`，优先于忙和超时。新请求在调度锁内清除过期等待项和过期预约，有效租约仍独占核心。`build_lease` 在同一把锁内复查代次并开始计量。旧请求迟到时只撤销与自身代次匹配的预约，不影响已取得核心的新请求，也不累计作业数。

`CoreLease` 按实际取得的 `acquired_mask` 计量，归还核心前结束计量。沿用 #47 的统计规则，先采结束时间再释放核心，每次排队退出只记一次等待时长。调度锁内仅短暂读取计量状态，频压读写在锁外完成。

## 2. 实板对照

同一启动中先测默认固定档，再启用调频。使用专用空闲板卡，确认没有其他服务提前修改 NPU 档位。为避免沿用旧参考，脚本只接受新输出目录。

### 2.1 构建与环境

负载工具采用集成 #51 后[任务 7](../task7) 的 `bench.c`、`gem.h` 与 RKNN 2.3.2 头文件。提交 `fa8abeaff` 使用上一帧实际结束时间判断采集时长。在存放工具源码和本目录 C 文件的主机目录编译并核对所需 GLIBC 版本，原板不提供 GLIBC_2.38。

```sh
aarch64-linux-gnu-gcc -O2 -Wall -Wextra -Werror -std=gnu11 -Wl,--build-id=sha1 -s -rdynamic -I"$RKNN_INCLUDE" bench.c -ldl -pthread -o bench
aarch64-linux-gnu-gcc -O2 -std=gnu11 opp.c -o opp
aarch64-linux-gnu-gcc -O2 -std=gnu11 guard.c -o guard
aarch64-linux-gnu-readelf --version-info bench opp guard | grep GLIBC_
```

板端将三个程序、`compare.sh`、`cycle.sh`、`placement.sh` 和 [RK3576 MobileNet V1](https://github.com/airockchip/rknn-toolkit2/blob/42aa1d426c0a9e0869b6374edba009f7208a1926/rknpu2/examples/rknn_api_demo/model/RK3576/mobilenet_v1.rknn) 放在同一目录，模型命名为 `mobile.rknn`。A 使用 `/opt/rk3576-npu-demo/tennis-rk3576-heads-fp16.rknn`，两个模型共用该目录的 `input.ppm` 和 `librknnrt.so`。

### 2.2 采集与核对

主机可在本目录用 `python3 -B -m unittest -v test_compare` 测试核对脚本。测试用模拟记录覆盖重复采样、超出负载区间、读回错误、结束标记异常、无效请求被接受及恢复失败，不能代替实板数据。

板端运行 `sh compare.sh trial-01` 并保留控制台与内核日志。固定和动态两组分别让 A、B 绑定核心掩码 1、2 并发采集 61 秒。多出的 1 秒用于吸收两个进程的启动偏差，`verify.py` 仍要求每进程及共同测量区间都不少于 60 秒。每帧对照同一组单跑参考，检查运行前后文件摘要。固定组应全程为 800 MHz / 800 mV。动态组应从空闲低档升至高档，停止推理后回到低档。脚本还检查 750 MHz、直接写电压和降权后的频率请求被拒绝。随后用 A 模型再推理 30 帧，逐帧与单跑基准对照，并确认返回空闲低档。保留 invalid.opp、guard.log、recovery.log 和 recovery-after.opp。

复制结果目录回主机，运行 `python3 -B verify.py trial-01`。脚本核对 `mobile.rknn` 为普通文件且与清单摘要一致，并检查固定档结束、开启调频和动态组首次读回的先后顺序。初始读数不得晚于第 −2 帧的起点。每组从第 0 帧到最后一帧结束，两进程各自的测量区间及其交集均须达到 60 秒，尾部 `MEM` 记录不补时。三次负载期读数须递增且均在交集内。两个进程的测量窗口重叠不能单独证明异核硬件并行。

### 2.3 连续升降档与核心分配

要复现实板完整对照，在尚未启用调频的一次启动中采用以下命令代替上一节的单次运行。板端需有 `timeout`、`tar` 和原板的动态加载器。`cycle.sh` 复用前一阶段的输入和参考，每轮让模型 A 在掩码 1 上运行 60 帧，核对空闲、负载中及停止后的读回。随后用 #35 的参数跑同核与异核各一轮。A 固定掩码 1 运行 40 帧，B 分别用掩码 1、2 运行 800 帧。请从启动调频前开始保留控制台日志，直到最后一次空闲读回。

```sh
mkdir trial-01
sh compare.sh trial-01/eight
sh cycle.sh trial-01
sh placement.sh trial-01/eight
```

把 `trial-01/eight` 和子目录 `placement` 中的日志、`.opp`、`inputs.sha256`、`mobile.rknn` 与 `complete` 一起复制到主机。两份模型和清单必须一致。按时间顺序传入控制台记录。若前两阶段与核心分配各保存一份日志，在本目录运行以下命令。

```sh
python3 -B check_board.py trial-01/eight --placement trial-01/eight/placement \
  --console main.txt placement.txt
```

脚本检查逐帧一致性、掩码、提交计数、采样时序和 15 次切换。串口可能把相邻 CPU 的 printk 行交错送达，因此按内核单调时间戳核对切换顺序。若单核三轮数据单独存放，另传 `--repeat 目录`。只复核本轮 75 条内核记录时运行 `python3 -B check_board.py --console board-a/recheck-51.txt`。

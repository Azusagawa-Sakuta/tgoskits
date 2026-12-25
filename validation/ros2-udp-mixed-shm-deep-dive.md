# mixed 稀疏丢帧与 SHM 30 分钟 gap 的后续诊断（2026-12-25）

本轮目标：尝试解决两项已知失败——
1. StarryOS mixed UDP/SHM 短矩阵和 30 分钟 run 的稀疏丢帧；
2. 10 进程 SHM 30 分钟 soak 的 imu→estimate / estimate→decision 稀疏 gap。

结论（当时）：SHM 30 分钟 soak 的稀疏 gap 已通过 tmpfs 输出/spool 解决并验证（commit `10c14e8`）；mixed 的稀疏丢帧当时未解。**后续 `50abd30` 已修复 mixed：SHM segment 64MiB、UDP mixed 默认 depth32，见 `ros2-udp-mixed-trace-diagnosis.md` §6 和主报告 §12。**

## 1. SHM 全局停顿：ext4 输出 vs tmpfs 对照

所有命令在 StarryOS（当前基线内核 `1727d36c…`，commit `683c097`）上运行，10 进程 light soak、`--interval 2`，没有设置 `ROBOT_BENCH_WORKER_CPUS`（与原始 30 分钟 SHM soak 一致）。

| 输出位置 | 时长 | 丢包 | worker tick 停顿 |
| --- | --- | --- | --- |
| `/root/issue70-runs/shm-soak-ext4-4m`（ext4） | 240 s | **FAIL** imu→estimate 丢 1/11984 | 581.2 s 处全部 worker tick 337–565 ms；`e2e` camera/decision max 达 300 ms 级 |
| `/root/issue70-runs/shm-soak-pinned-ext4-4m`（ext4；supervisor 与 worker 均 CPU0–6） | 240 s | PASS 0 丢包 | 1481 s 处全部 worker tick 522–783 ms |
| `/tmp/shm-soak-tmpfs-4m`（tmpfs） | 240 s | **PASS 0 丢包** | 所有 worker 最大 tick 304 ms，无 >320 ms |
| `/tmp/shm-soak-tmpfs-30m`（tmpfs） | 1800 s | **PASS 全链路 0 丢包**；`CLEANED_SHM` 清理 1 个端口文件 | 所有 worker tick 最大 337 ms（仅 w1 一次），无 600 ms 级全局停顿 |
| `/root/issue70-runs/shm-spool-4m`（最终 ext4，`--spool-dir /tmp`） | 240 s | **PASS 0 丢包**，`robot-bench verify` PASS | 所有 worker tick 最大 308 ms；验证 `10c14e8` 端到端 |

另外，原 30 分钟 ext4 soak 的 5 个全局 tick stall（195.8、795.8、1390.8、1535.8、1831 s）在每个 stall 后下一次 `resources.jsonl` 采样中，都能看到：
- `mem_available_kib` 同时上升约 **1,050–1,100 KiB**；
- worker 总 `cpu_ticks` 相对通常 2 s 增量约 30 ticks 上升到约 53 ticks（恢复后处理积压）。

这看起来像一次约 1 MB 的周期性系统/文件系统事件。4 分钟 ext4 对照在 581 s/1481 s 也出现类似长的全局 tick 停顿；同期 tmpfs 的 4 分钟对照没有任何 >320 ms tick，且零丢。**暂定判断：SD 卡 ext4 上的日志/资源文件写回会造成全局调度停顿，这些停顿又可能让浅的 DDS history 溢出，产生 SHM soak 的稀疏 gap。** 这是当前最强证据，但仍不是内核级根因（没有抓 writeback 栈）。

### 已实施修复（commit `10c14e8`）

- `bench.py` 新增 `--spool-dir /tmp`：测量期所有 worker 日志、资源采样、manifest 写 tmpfs 临时目录；所有 worker 退出且 audit 结束后，自动 `copytree` 到 `--output` 指定的持久路径并删除临时目录。没有改变被测协议路径，只避免测试记录 I/O 干扰。
- 验证：直接 `--output /tmp` 30 分钟 soak 全链路零丢；`--spool-dir /tmp --output /root/issue70-runs/shm-spool-4m` 4 分钟最终结果在 ext4，零丢包、所有 tick≤308ms、`robot-bench verify` 通过，文件完整复制。
- README 已写明该用法和实验依据；`test_bench.py` 增加 `--spool-dir` 解析测试，Python 测试 **19/19 PASS**。

## 2. mixed UDP：不是深度/缓冲/绑核单个参数能解决

所有 mixed UDP 用 5 进程、`ROBOT_BENCH_WORKER_CPUS=0,1,2,3,4,5,6`（除特别说明），输出都在 tmpfs，时长 2–4 分钟。结果：

| 配置 | 结果 | camera | 备注 |
| --- | --- | --- | --- |
| 基线（tmpfs，4 min，未 pin supervisor） | **FAIL** | sent 6928 / recv 6903 / lost 25 / gaps 25；28.867 Hz | `decision→control` mean 5.57 s、max 11.0 s（无丢包） |
| tmpfs，4 min，supervisor+worker 均 CPU0–6 | **FAIL** | sent 6924 / recv 6885 / lost 39 / gaps 39；28.85 Hz | `decision→control` mean 6.39 s、max 13.5 s（无丢包） |
| `--depth 64`，tmpfs，4 min | **FAIL（更差）** | lost 316/6294；sent 26.225 Hz；部分 latency >16 s | 深度越大越慢，排除“8 深度溢出是主因” |
| RCVBUF 上限 4→8 MiB（有效16 MiB，内核候选 `91fe8711…`），DDS receiveBufferSize 8 MiB，tmpfs，4 min | **FAIL（更差）** | lost 74/6916；28.817 Hz；camera mean 101 ms | 排除“8 MiB 接收缓冲太小是主因”；实验内核已回退 |
| per-slot CPU map（w2→CPU6，w0→5，w1→4，w3→2，w4→3；supervisor 0,1），tmpfs，2 min | **FAIL（显著更差）** | lost 205/3204；26.7 Hz | 说明让 scheduler 在 0–6 自由选择更好 |
| 全部 worker 限到 A72 CPU4–6，tmpfs，2 min | 板子串口失去响应 5+ min，Ctrl-C 无效，断电重启 | 无结果 | 该实验不采用；之后不再做全核限制 |
| `--processes 10`（camera、control 独立 worker），2 min | 运行结束时报 worker shutdown 超时，FAIL；无 summary 可比 | — | 不能直接解决；10 进程对 mixed 过重/退出路径不稳定 |
| mixed-udp + `rmw_take_trace.so`，tmpfs，2 min | **PASS**，0 丢 | sent3473/recv3473，28.94 Hz；decision→control mean 1.87 s | 说明丢帧是概率性的；tracer 的每 take 开销可能改变调度，不能作为常规验证 |

- 4 分钟失败的 camera 丢帧都是 **内部 gap**（`lost==gaps`），不是窗口尾帧；camera `sent_hz` 本身只有 28.85，达不到 30 Hz。
- 同一 2 分钟 trace run 的 `w2`（camera+control）仍有大量 320–360 ms tick，但 0 丢包；`decision→control` 延迟仍可达 3.5 s。**高延迟和丢帧相关但非必然。**
- 目前证据支持：**camera worker 的同步 publish/协议发送路径持续吞吐只到 ~28.9 Hz（目标30），容量余量不足，偶发停顿就会造成 DDS 队列/接收端溢出**。单纯加大 history、RCVBUF 或固定 CPU 都使情况更差；需优化 UDP loopback 的 CPU 热路径（checksum/拷贝/批量唤醒）或降低目标速率，尚未完成。
- 此前 3 秒 quick 偶尔 PASS 也符合这个结论：短窗口未遇到溢出；4 分钟更容易暴露。

## 3. 修复前状态 / 不要误报（后续见 `50abd30`）

- mixed UDP/SHM 的稀疏丢帧仍未消除；不能把 matrix/30min 结果标为通过。
- 30 分钟 tmpfs SHM soak 的结果将决定“ext4 写回是 SHM gap 主因”是否成立；即使 30 分钟通过，fastrtps_port 清理竞态仍只是 supervisor 卫生清理。
- 没有真实 Ethernet 对端回归；没有修改 IPv6 扩展头支持。
- 本轮实验性内核/参数已回退：`/boot/starryos.bin` 恢复 `1727d36c…`，DDS profile 恢复4 MiB，board `bench.py` 恢复 committed 版本（无 CPU map 实验代码），WSL `tgoskits` 停在 `683c097` 且工作区干净。

## 4. 30 分钟 tmpfs SHM 验证（通过）

命令：

```sh
cd /root/robot-bench-run
unset ROBOT_BENCH_WORKER_CPUS
./robot-bench --mode soak --processes 10 --transport shm --duration 1800 \
  --ready-timeout 30 --interval 2 --output /tmp/shm-soak-tmpfs-30m
```

- 结果：**PASS**，round 1 全部链路 `lost=0, gaps=0`。
  - imu→estimate：89,999/89,999；estimate→decision：89,999/89,999；
  - lidar/camera/cloud/vision 各 18,000/18,000；decision/control/chassis 各 17,999/17,999；
  - `CLEANED_SHM fastrtps_port27914`，退出后 `/dev/shm` 无残留（清理功能生效）；
  - tick：只有 w1-g0 一次337 ms、其余最大≤315 ms；无之前 ext4 30min 的 600ms 级全局停顿。
- 原始串口：`artifacts/shm-soak-tmpfs-30m.txt`；对照 ext4 4min 输出 `artifacts/shm-soak-ext4-4m.txt`、`artifacts/shm-soak-pinned-ext4-4m.txt`；spool 4min `artifacts/shm-spool-ext4-4m.txt`。

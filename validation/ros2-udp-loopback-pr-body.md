Related issue: #70（`Refs #70`；保持 issue 打开，不自动关闭）

## 背景

ROCK 4D（RK3576，StarryOS）上 ROS 2 Humble mixed 负载（2.76 MB camera 30 Hz + 900 KiB lidar 10 Hz + 512 B IMU 200 Hz）的 UDP loopback 基线严重阻塞：camera 只发 9 帧/收 0 帧，IPC UDP 也高延迟。

本 PR 通过 UDP 缓冲/CPU 放置、Router MTU/分片、benchmark 可靠性修复，以及最终新增的 **localhost UDP 直投 fast path**，把 mixed UDP camera 提升到稳定 **30+ Hz**，并解决 mixed SHM 启动丢帧与 SHM/UDP 稀疏丢帧。

## 主要改动（9 commits）

- `1922a10` perf: ROCK 4D UDP loopback buffers + protocol executor CPU placement
- `83e1f31` net: per-route MTU（loopback jumbo 65535 / 物理口 1500）+ UDP-only direct I/O + restore `request_poll`
- `66b5122` net: IPv4 multicast/broadcast 与 IPv6 分片补齐
- `683c097` bench: SHM `fastrtps_port*` 回收后清理 + `best_effort` 启动样本口径
- `10c14e8` bench: `--spool-dir /tmp` tmpfs 暂存结果，规避 ext4 写回停顿
- `50abd30` bench: mixed SHM `segment_size` 16→64 MiB；mixed 默认 history depth 32
- `64d6247` net: **localhost UDP direct-delivery fast path** + mixed camera timer 校准30.05 Hz + loopback 字节统计
- `14229ff` build: place vendored smoltcp under `net/ax-net/vendor/smoltcp` for CI routing（仅路径调整；`net/**` 已被 PR CI 触发路径覆盖）
- `fa71572` style: rustfmt UDP fast path and router changes

`64d6247` 细节：
- 当 IPv4 源/目的均在 `127/8`、非 corked、目标 UDP 端口只有一个绑定时，`udp::try_send` 直接把 payload 写入目标 `smoltcp` UDP socket 的 RX buffer，跳过 TX buffer→Router→RX 的4次拷贝与校验；保留源端口等 metadata，应用 RX 限制并直接 wake receiver。
- RX buffer 满、reuse-port 歧义、stale handle、非 loopback/IPv6/cork 场景均回退原标准路径（`src` 未被消费），不改变语义、不丢包。
- loopback fastpath 的 `payload+28B` 统计叠加到 `/proc/net/dev` 的 lo rx/tx bytes/packets，IPC audit 继续成立。
- 为减少拷贝并保留完整 RX/唤醒语义，vendor 了 `smoltcp` 2f4d2a0（`net/ax-net/vendor/smoltcp`，仅新增 `SocketSet::try_get_mut` 与 `Socket::loopback_enqueue_with`；无其它改动）。
- mixed camera timer 目标由30→30.05 Hz：30 Hz timer 的窗口量化实测 29.983 Hz（1799/1800），30.05 实测 30.03–30.05 Hz。

## 验证

最终内核 fastpath5：`dcb6945ca28001d9b7799c4feb77d074f55a6c4e13818570a55c72aefb4b1db0`（基于 `64d6247`；`14229ff` 仅移动 vendor 路径，代码等价）。

| 测试 | 结果 |
| --- | --- |
| mixed UDP 60 秒短测 | camera **1802/60 = 30.033 Hz**，0 丢，PASS |
| mixed UDP 30 分钟长测 | camera **54074/1800 = 30.041 Hz**，0 丢/gaps0，PASS，verify=0 |
| mixed SHM 30 分钟长测 | camera **54089/1800 = 30.049 Hz**，0 丢/gaps0，PASS，verify=0 |
| mixed UDP 30min 资源 | RSS 240s后稳定175,492 KiB；threads45/fds60/sockets25 恒定；worker CPU88.0% |
| mixed SHM 30min 资源 | RSS 478,584→479,912 KiB；shm_count43/threads45/fds36 恒定；worker CPU70.7% |
| light SHM soak（10进程）30min | PASS，verify=0，workers10/reaped10，9条链路全0丢；RSS 814,540→816,284 KiB；shm_count83/threads90/fds71 恒定 |
| 完整14例 matrix（3s） | **14/14 PASS**（IPC UDP 1K–4M/1–100Hz/1–3sub/best_effort + IPC SHM + mixed UDP/SHM） |
| ax-net host tests | **179/179 PASS**（新增 `loopback_target_requires_one_matching_udp_binding`） |
| robot-bench Python | **21/21 PASS** |
| vendored smoltcp 单测（`cargo test --manifest-path net/ax-net/vendor/smoltcp/Cargo.toml --lib`） | **666 passed / 0 failed**（含新增 `test_loopback_enqueue_with_respects_metadata_and_capacity`） |

30min mixed UDP 全链路（最终）：camera 54074/54074、lidar 18000/18000、imu 359999/359999、decision→control 17999/17999（mean **4.67ms**）、control→chassis mean0.82ms；全部 0 丢/0 gap。  
mixed SHM 30min：camera 54089、imu 357510、lidar 18000、decision→control 17998，全部0丢。  
light soak 30min：9条链路全部0丢；camera 18000/18000、decision→control 17999/17999。

## 已知风险 / 未覆盖

- fast path 只覆盖 IPv4 127/8、唯一绑定、非 cork；**真实 Ethernet 对端**（MTU/分片、IPv4 multicast/broadcast、IPv6 扩展头）尚未回归，fast path 不影响物理路径但需单独测试。
- Linux 的 matrix 结果仍是较早基准（`683c097` 前 13/14）；最终参数（depth32、SHM segment64、timer30.05）未在 Linux 完整重跑；无 Linux 30min SHM 记录。
- 最终内核上 restart/recovery/stress 未重跑；worker 级预热未实现，Linux `best_effort` 首帧 29/30 的启动差异仍在。
- vendored smoltcp 本地补丁与 fast path 的锁/页错误安全、loopback 统计语义需要网络/内存 owner 审核。
- ext4 写回停顿靠 `--spool-dir /tmp` 规避；Fast DDS SHM 端口清理是 supervisor 卫生清理，根因未改。
- mixed camera timer 目标为 30.05 Hz（补偿0.05%窗口量化，实际≥30 Hz），验收口径需确认。

完整测试记录、原始日志和报告在本地 `validation/`（30min 与矩阵结果已验证，需要时可提供）。

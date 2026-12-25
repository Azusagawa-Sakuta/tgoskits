# StarryOS 最终验证（整盘重写后的干净 SD，fastpath6 + strict zero）

日期：2026-12-25。板卡 ROCK 4D (RK3576)，StarryOS 10.0.0 (aarch64)，8 SMP。

## 背景

板端曾出现 `best_effort` 收到 0 帧、串口失联、写入不落盘等问题。逐项排查后确认是 **SD 根文件系统损坏 / 存储不稳定**（板端 `sync(2)` 报 `Vfs(FilesystemCorrupted)`，同尺寸文件哈希全不匹配）。用 Win32DiskImager CLI 对 4GB SD **整盘重写**准备好的镜像并回读校验成功（Verify successful, 3m28s；总耗时 9m49s）后，板端恢复：

- 运行时 `/boot/starryos.bin` SHA-256 = `b465f0ea3d2fe6dcd9278dd38695600762b76ffdbe35435f824add226e9edb75`（fastpath6）
- `/root/robot-bench-run/robot-worker` = `bde4d38b0d04980624f400dc73484009191784f06ee74b6bb7644c88568feceb`（gated warmup，仅在 Linux 的 best_effort 预热）
- `bench.py` = `03f24dbc3ab354aad6c2bcb726fb87f0ce2b9ed12cbcee55e564acc5b455c8db`
- `matrix.py` = `3ed24ba7d1166734c007a41b79b4f874a666e54a8b93d2f23e39f9a5b955b971`
- `workload.py` = `23f88ae5632017087455eb1f6be7448e8104d745ba8152c2d4d17ada52a8decf`
- 板端 ext4 写测试 `echo hello > writetest.txt; sync; cat writetest.txt` 成功，无 `FilesystemCorrupted`。

镜像的 BOOT(FAT) 根目录含 9 个启动文件：`boot.scr`、`boot.cmd`、`boot-direct.scr`、`boot-direct.cmd`、`entry.bin`、`rock-4d.dtb`、`rock-4d-direct.dtb`、`starry.itb`、`starryos.bin`；`boot.scr` 通过 `fatload mmc 1:1 0x60200000 starryos.bin` 加载 fastpath6。

## 验证命令

```sh
cd /root/robot-bench-run
export ROBOT_ROS_PREFIX=/opt/ros2-loopback
export ROBOT_BENCH_WORKER_CPUS=0,1,2,3,4,5,6

./matrix.py --sweep qos --output /tmp/after-fullflash-qos --duration 3 --ready-timeout 23 --allow-failures
./matrix.py --output /tmp/after-fullflash-matrix --duration 3 --ready-timeout 23 --allow-failures
./smoke.sh /tmp/after-fullflash-smoke
```

## 结果

| 测试 | 结果 | 证据 |
|---|---|---|
| `qos` sweep（reliable + best_effort） | **2/2 PASS**，`failures=0`，exit 0 | 日志 `artifacts/starry-after-fullflash-qos.txt` |
| 完整 matrix（默认全部 14 例，strict 0 丢包） | **14/14 PASS**，`failures=0`，exit 0 | `validation/ros2-udp-starry-after-fullflash/after-fullflash-matrix/` |
| 默认 `smoke.sh`（9 例） | **9/9 PASS**，exit 0 | `validation/ros2-udp-starry-after-fullflash/after-fullflash-smoke/` |
| 覆盖项 | 1K/64K/256K/1M/4M；1/10/30/100Hz；1/2/3 subscribers；UDP SHM；mixed UDP/SHM；restart/recovery/soak/many/split/composed | 同上 |

`ipc-1M-10hz-1sub-udp-best_effort` 在严格零丢包（`max_loss_pct=0`，Starry 不启用 Linux warmup）下 PASS，说明此前该用例 `received=0` 是 SD rootfs 损坏导致，不是 fastpath6/worker 改动引入。

## 追加：Linux 最终 gated matrix 与 Starry stress

- **Linux（最终 gated worker `bde4d38b…`，strict 0 丢包，不设 CPU affinity）完整 14 例 matrix：14/14 PASS，`failures=0`**；证据 `validation/ros2-udp-linux-final-gated-matrix/linux-final-gated-matrix/`、`artifacts/linux-final-gated-matrix.txt`。
- Starry `--stress` 追加项（干净 SD，最终 fastpath6 + worker `09fab3d0…`/bench `94d51fed…`/smoke `3d7cc268…`）：
  - **PASS**：mixed-udp、soak10（`--stop-timeout 60`）、recovery10、**split20**（`--depth 32 --stagger-ms 1000 --ready-timeout 180 --stop-timeout 60`）。
  - **`./smoke.sh --stress` 13/13 PASS，exit0；`SHM after=0`，无残留 `robot-worker`**。完整矩阵 14/14 PASS（`final-matrix-new`，SHM after=0）。
  - split20 修复（`897c77b`）：Starry 在写完最终 `end` 后、析构 executor/stages 前于 main 线程直接 `_exit(status)`（Linux 保留正常 shutdown）；`bench.py` 清理本轮新建的全部 `fastrtps_*` 段与 `sem.fastrtps_*` 信号量；`smoke.sh` 给 split20 加 stagger1000/depth32/ready180/stop60，soak10 加 stop60。
  - 证据：`validation/ros2-udp-starry-final/`（`final-stress5`、`final-matrix-new`）、`artifacts/starry-final-smoke-stress5.txt`、`artifacts/starry-final-matrix-new.txt`、`artifacts/starry-final-evidence2.tgz`。

## 其它

- 本次整盘写入使用仓库外的干净镜像；写入/回读校验成功。
- 原归档 `validation/matrix-fastpath5-final/` 等保持不动；本目录为最终干净 SD 结果。

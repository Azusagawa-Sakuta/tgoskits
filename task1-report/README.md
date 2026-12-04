# 任务一：让 UDP 接收缓冲区按套接字生效

## 0. 提交信息

| 项 | 值 |
|---|---|
| 基线 | `MF-B/tgoskits` @ `ee5248cdf`（rk3588: probe HYM8563 RTC resources from the device tree） |
| 工作分支 | `task1/udp-rcvbuf` |
| 提交 | `fix(ax-net): make SO_RCVBUF/SO_SNDBUF effective per UDP socket` |
| 改动文件 | `net/ax-net/src/udp.rs` |

复现本报告只需：

```bash
git checkout task1/udp-rcvbuf
git diff ee5248cdf..HEAD -- net/ax-net
```

## 1. 问题定位

1. **`net/ax-net/src/general.rs`** — `GeneralOptions::set_option_inner` 对
   `SendBuffer/ReceiveBuffer` 是空实现，但返回 `Ok(true)`：

   ```rust
   O::SendBuffer(_) | O::ReceiveBuffer(_) => {
       // TODO(mivik): implement buffer size options
   }
   ```

   `Configurable::set_option` 根据这个 `true` 认为选项受支持，syscall 层于是返回 0 ，值被直接丢弃。

2. **`net/ax-net/src/udp.rs`** — `UdpSocket::get_option_inner` 对 `ReceiveBuffer`
   直接返回常量 `UDP_RX_BUF_LEN`，与设置值无关。

3. **`net/ax-net/src/udp.rs` — `UdpSocket::new`** — 真正的接收缓冲区在这里一次性分配：

   ```rust
   smol::PacketBuffer::new(vec![PacketMetadata::EMPTY; 256], vec![0; UDP_RX_BUF_LEN])
   ```

   smoltcp 的 `PacketBuffer` 容量在构造时由 `Vec` 的长度固定，之后没有 resize 接口。
   所以即使把设置值存下来，真实的接收队列也永远是 64 KiB。

**结论**：`setsockopt(SO_RCVBUF, 8 KiB/128 KiB)` 都成功、`getsockopt` 都返回 65536，
且两个 socket 的实际排队能力都是 64 KiB。

## 2. 实现说明

### 2.1 每 socket 的有效容量

- `UdpSocket` 新增 `recv_buf_size` / `send_buf_size`，初值为原来的
  `UDP_RX_BUF_LEN` / `UDP_TX_BUF_LEN`（64 KiB），保持默认行为不变。
- 遵循 Linux 语义：

  ```text
  effective = clamp(requested, 0, SOCK_MAX_BUF) * 2
  effective = max(effective, SOCK_MIN_BUF)
  ```

  `SOCK_MIN_BUF = 2048`，`SOCK_MAX_BUF = 4 MiB`。
  `getsockopt` 返回这个有效值。

### 2.2 重建 smoltcp socket

`rebuild_socket(recv_cap, send_cap)`来完成 resize 的功能：

1. `flush_egress()`：先把已排队的发送数据派发出去。
2. 把旧 socket 的接收队列逐个 `recv()` 出来，暂存到 `carryover`。
3. `SOCKET_SET.udp_unbind(old)`，然后按新容量创建 `smol::PacketBuffer`。
4. 重新 `bind` 原 `local_addr`，并重新登记 `SOCKET_SET.udp_bind`；失败则回滚。
5. 发布新 handle、移除旧 socket，最后把暂存的数据报放回 `carryover`。

锁顺序固定为 `resize_lock -> local_addr -> handle`；`with_smol_socket` 在整个访问期间
持有 handle 锁，避免 resize 与并发 send/recv 使用失效 handle。

### 2.3 缩容时已排队报文的处理

- 缩容同样走 `rebuild_socket`：旧队列里的数据报**全部**搬进 `carryover`，不会因为新容量
  更小而丢弃。
- `try_recv` **优先消费 `carryover`**，再读新 socket；`poll()` 在 `carryover` 非空时
  也报告 `IN`。
- 因此大档调小档后，之前已入队的报文仍按原序、原内容读出；读空之后新到的报文才受
  小档容量限制。

## 3. 复现命令

```bash
# 宿主单测
cargo test --locked -p ax-net --features host-test --lib

# 只跑本次新增的用例
cargo test --locked -p ax-net --features host-test --lib sock_buf_tests -- --nocapture
```

Linux 回环对照：

```bash
python3 rcvbuf_linux.py
```

Guest（ChenlongOS/StarryOS）对照：

```bash
musl-gcc -static -O2 -o rcvbuf_test rcvbuf_test.c
./rcvbuf_test
```

## 4. 结果

### 4.1 Linux 回环（`python3 rcvbuf_linux.py`，实测）

| 场景 | 请求值 | Linux 读回 | 实收报文数 | 实收字节 |
|---|---|---|---|---|
| 小档 | 8192 | 16384 | 8 | 8000 |
| 大档 | 131072 | 262144 | 114 | 114000 |
| 缩容 | 131072 -> 8192 | 16384 | 50 | 49950 |

200 个 1000 字节报文在发送结束后才被读取；小档只保住 8 个，大档保住 114 个

### 4.2 缩容用例

- Linux：先向 131072 档 socket 发 50 个报文，再将 `SO_RCVBUF` 调成 8192，
  `getsockopt` 读回 16384，50 个报文全部读出且序号有序
- 本仓库：`carried_over_datagrams_are_delivered_first` 覆盖同一语义——resize 后的
  暂存队列先于新报文、按 FIFO 顺序交付。

### 4.3 宿主单测

```text
test result: ok. 172 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

其中新增 3 个：

- `udp::sock_buf_tests::rcvbuf_is_per_socket_and_follows_linux_doubling`
- `udp::sock_buf_tests::rcvbuf_clamps_to_linux_limits`
- `udp::sock_buf_tests::carried_over_datagrams_are_delivered_first`


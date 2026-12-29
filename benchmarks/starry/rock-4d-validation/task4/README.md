# ROCK 4D 普通用户共享内存传图

ROCK 4D 启动后 `/dev/shm` 原为 0755。UID 65534 在 UDP 对照中可以传图，在纯 SHM 配置下创建共享段时返回 `EACCES`。每次开机手动修改权限不便复现。

## 1. 验证结果

实测使用 RK3576 上的 ChenlongOS。以下记录采自当时的板端环境，离线程序只读取归档文件。

### 1.1 实测记录

启动后目录为 1777，两种传输均通过 8/8 帧。纯 SHM 的回环字节增量为 0，UDP 对照每向增加 1,908,388 字节。跨用户删除限制验证通过。

### 1.2 离线复核

在本目录运行 [`verify.py`](verify.py) 可复核[实测记录](receipts.txt)中的进程 UID、八帧序号与长度、回环计数和目录保护结果。复核只需 Python 3 标准库。

```sh
python3 -B verify.py
python3 -B -m unittest -v test_verify
```

`check_sticky()` 在 `final-probes` 段逐行核对跨用户删除文件、删除目录、改名和覆盖已有目标的拒绝结果，以及文件所有者删除自己文件的成功记录。对删除文件、改名和覆盖目标，还要分别确认操作失败后原有条目仍在。每项必须恰好有一条完整的 `PASS:` 记录。该段出现 `FAIL:` 或归档中出现同名重复段时，脚本以非零状态退出。

[`test_verify.py`](test_verify.py) 在临时目录中运行同一校验脚本，验证原始记录通过，并检查缺行、重复、结果冲突和不完整的成功记录能否被拒绝。测试不改写原始归档。实板复现仍需另行提供 `image-run` 工具和 ROS 环境。

## 2. 实板复现

将共享 tmpfs 根目录默认权限设为 1777，保留显式挂载模式覆盖。利用 sticky bit 限制普通用户删除其他用户的文件，补充创建、删除和重命名回归用例。

### 2.1 环境准备

主机在本目录交叉编译 `aarch64-linux-gnu-gcc -O2 -Wall -Wextra -Werror probe.c -o probe`，将产物传到独立的板端测试目录。在隔离的测试系统以具备挂载权限的用户运行 `./probe`，检查传统挂载和文件系统上下文接口在未指定或显式指定 mode 时的行为。

### 2.2 操作步骤

共享内存实验使用原卡 `/opt/ros2-loopback` 的 image-run 和 XML，在角色入口加印 UID。以 nobody 运行 `image-run /opt/ros2-loopback/shm-image.xml 52`，再换成 `udp-loopback.xml` 和域 53。两次各传 8 帧，每帧 230400 字节。对照 `/proc/net/dev` 中 lo 的收发字节增量，纯 SHM 为 0，UDP 每向 1,908,388。`/proc/net/snmp` 的 UDP 行未变化，不能单凭该行区分。

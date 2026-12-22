# portable-pty

`portable-pty` 是一个跨平台的 Rust 伪终端（PTY）库。它让应用在终端环境中启动 Shell 或命令行程序，向进程发送输入、读取输出，并在窗口变化时调整终端大小。Linux 和 macOS 使用 Unix PTY，Windows 使用 ConPTY。

本仓库从 [WezTerm 的 `pty/` 目录](https://github.com/wezterm/wezterm/tree/d3ea91de7c80dbf1d4833c1e636ca4c9efe42630/pty) 提取，为 ZzClawTerm 独立维护。当前基线保留了上游源码、示例和提交历史，可以脱离 WezTerm 工作区构建。`main` 保留独立构建基线，`zzclawterm` 在此基础上移植了 NyaTerm v2.1.7 使用的可取消写入、Windows 环境刷新、子进程管理和 ConPTY 回退。

## 快速体验

安装 Rust 和 Cargo 后，在仓库根目录运行：

```sh
cargo run --locked --example whoami
```

示例会在伪终端中执行 `whoami`，打印子进程的退出状态和读取到的用户名。要体验交互式会话，可以在安装了 Bash 的环境中运行 `cargo run --locked --example bash`，输入 `exit` 退出。

## 在 Rust 项目中使用

本仓沿用上游版本号 `0.9.0`。本地联调可使用 `path` 指向本分支的工作区。产品分支发布后，开发时可以按下例引用；正式构建请将 `branch` 换成 `rev` 并锁定验证过的完整提交号。

```toml
[dependencies]
portable-pty = { git = "https://github.com/jackfahdinfork/portable-pty", branch = "zzclawterm" }
```

下面的例子在 Linux 或 macOS 上创建一个 30 行、100 列的伪终端，让子进程通过 `stty size` 读取实际尺寸。运行后应看到 `30 100`。

```rust
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use std::io;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let pair = native_pty_system().openpty(PtySize {
        rows: 30,
        cols: 100,
        ..PtySize::default()
    })?;

    let mut cmd = CommandBuilder::new("stty");
    cmd.arg("size");
    let mut child = pair.slave.spawn_command(cmd)?;
    // 释放父进程持有的从端，子进程退出后主端才能读到 EOF。
    drop(pair.slave);

    let mut reader = pair.master.try_clone_reader()?;
    io::copy(&mut reader, &mut io::stdout())?;
    let status = child.wait()?;
    if !status.success() {
        return Err(format!("stty 退出码：{}", status.exit_code()).into());
    }
    Ok(())
}
```

交互式程序需要持续读取输出。可以用 `pair.master.take_writer()` 取得输入流，并在窗口变化时调用 `pair.master.resize(...)`。每个主端只能取出一次写入流。完整的读写与进程回收流程见 [Bash 示例](examples/bash.rs) 和 [异步示例](examples/whoami_async.rs)。

需要在关闭会话时中断阻塞输入，可改用 `pair.master.take_cancellable_writer()`，将返回的写入流交给写线程，控制线程保留取消句柄并调用 `cancel()`。Windows 上应重复取消直到写线程退出。取消不会替代子进程的终止和回收。

Windows 默认使用系统 ConPTY。随包部署时，在打开第一个终端前调用 `portable_pty::win::configure_bundled_conpty` 并传入 DLL 绝对路径。用 `conpty_status()` 可查看实际后端及回退原因。

## 构建与测试

```sh
cargo build --locked
cargo test --locked --all-features
```

默认不启用可选特性。启用 `serde_support` 后，可通过 Serde 序列化和反序列化 `PtySize`、`CommandBuilder` 等类型。

源码基线、依赖调整和跨平台验证命令见 [维护记录](ZZCLAWTERM.md)。

## 许可证

沿用上游的 [MIT 许可证](LICENSE.md)，保留原作者 Wez Furlong 的版权声明。

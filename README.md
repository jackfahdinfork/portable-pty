# portable-pty

`portable-pty` 是一个跨平台的 Rust 伪终端（PTY）库。它让应用在终端环境中启动 Shell 或命令行程序，向进程发送输入、读取输出，并在窗口变化时调整终端大小。Linux 和 macOS 使用 Unix PTY，Windows 使用 ConPTY。

本仓库从 [WezTerm 的 `pty/` 目录](https://github.com/wezterm/wezterm/tree/d3ea91de7c80dbf1d4833c1e636ca4c9efe42630/pty) 提取，为 ZzClawTerm 独立维护。当前基线保留了上游源码、示例和提交历史，可以脱离 WezTerm 工作区构建。NyaTerm 的定制补丁尚未移植。

## 快速体验

安装 Rust 和 Cargo 后，在仓库根目录运行：

```sh
cargo run --locked --example whoami
```

示例会在伪终端中执行 `whoami`，打印子进程的退出状态和读取到的用户名。要体验交互式会话，可以在安装了 Bash 的环境中运行 `cargo run --locked --example bash`，输入 `exit` 退出。

## 在 Rust 项目中使用

将下面的依赖加入项目的 `Cargo.toml`。本仓库沿用上游版本号 `0.9.0`，使用 `rev` 可以准确指定这份独立维护的源码。

```toml
[dependencies]
portable-pty = { git = "https://github.com/jackfahdinfork/portable-pty", rev = "0acf5713829ae8021a584f9995b7240b07cba3ad" }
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

## 构建与测试

```sh
cargo build --locked
cargo test --locked --all-features
```

默认不启用可选特性。启用 `serde_support` 后，可通过 Serde 序列化和反序列化 `PtySize`、`CommandBuilder` 等类型。

源码基线、依赖调整和跨平台验证命令见 [维护记录](ZZCLAWTERM.md)。

## 许可证

沿用上游的 [MIT 许可证](LICENSE.md)，保留原作者 Wez Furlong 的版权声明。

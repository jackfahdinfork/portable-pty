# portable-pty 独立维护基线

本仓从 [WezTerm 的 pty/](https://github.com/wezterm/wezterm/tree/d3ea91de7c80dbf1d4833c1e636ca4c9efe42630/pty) 提取，保留原作者、提交历史与 [MIT 许可证](LICENSE.md)。版本号沿用上游的 `0.9.0`，请按 Git 提交锁定源码。

## 来源

- WezTerm 主仓提交：`d3ea91de7c80dbf1d4833c1e636ca4c9efe42630`。
- 最近一次修改 `pty/` 的提交：`55770be5a95c7fc2ec08babb0574501e7da8f9ab`。
- 过滤历史后的基线：`89991dc4400ee6838efe9f590ae38cbb4553dfff`，共 161 个提交。该提交的根目录树与上游的 `pty/` 均为 `7e422be0d22bf5fda7307cc1db4bb1cb3fe5df8d`。

后续同步时，在 WezTerm 的临时克隆中对新版本执行 `git filter-repo --subdirectory-filter pty --refs refs/heads/main`。先核对过滤后的历史与上述基线，再审查新增提交和上游根 Cargo.toml 的依赖变化。

## 独立构建

保留原始 `src/` 和 `examples/`。根清单补齐 WezTerm 工作区提供的依赖，改用 crates.io 的 `filedescriptor 0.8.3`，显式启用 `CreateProcessW` 所需的 `Win32_Security` 和序列化 `OsString` 所需的 `serde/std`。锁文件用于本仓验证。

本基线未移植 NyaTerm 补丁。移植前可对照 [原补丁记录](https://github.com/nyakang/portable-pty/blob/b7b3b462a798e5045674d8225cb37ba85d040d92/NYATERM.md)，注意上游已更换 Windows API 绑定，并将 `psuedocon.rs` 更名为 `pseudocon.rs`。

## 验证

在 Linux 上执行以下命令。交叉编译只检查构建兼容性，Windows ConPTY 和 macOS PTY 的运行行为需在对应系统验证。

```sh
cargo test --locked --all-features
cargo check --locked --all-features --all-targets --target x86_64-pc-windows-gnu --target x86_64-apple-darwin
cargo build --locked --lib --target x86_64-pc-windows-gnu
```

# ZzClawTerm 的 portable-pty 补丁

本仓从 [WezTerm 的 pty/](https://github.com/wezterm/wezterm/tree/d3ea91de7c80dbf1d4833c1e636ca4c9efe42630/pty) 提取，保留原作者、提交历史与 [MIT 许可证](LICENSE.md)。版本号沿用上游的 `0.9.0`，请按 Git 提交锁定源码。

## 来源

- WezTerm 主仓提交：`d3ea91de7c80dbf1d4833c1e636ca4c9efe42630`。
- 最近一次修改 `pty/` 的提交：`55770be5a95c7fc2ec08babb0574501e7da8f9ab`。
- 过滤历史后的基线：`89991dc4400ee6838efe9f590ae38cbb4553dfff`，共 161 个提交。该提交的根目录树与上游的 `pty/` 均为 `7e422be0d22bf5fda7307cc1db4bb1cb3fe5df8d`。

后续同步时，在 WezTerm 的临时克隆中对新版本执行 `git filter-repo --subdirectory-filter pty --refs refs/heads/main`。先核对过滤后的历史与上述基线，再审查新增提交和上游根 Cargo.toml 的依赖变化。

## 独立构建

`main` 保留原始 `src/` 和 `examples/`。根清单补齐 WezTerm 工作区提供的依赖，改用 crates.io 的 `filedescriptor 0.8.3`，显式启用 `CreateProcessW` 所需的 `Win32_Security` 和序列化 `OsString` 所需的 `serde/std`。锁文件用于本仓验证。

## 产品分支

`main` 基线为 `cd348c11824935b7ef9007e6b2aa23b46db48b85`。产品补丁仅维护在
`zzclawterm`。[NyaTerm v2.1.7 的参考仓](https://github.com/nyakang/portable-pty/blob/b7b3b462a798e5045674d8225cb37ba85d040d92/NYATERM.md)
使用发布包导入历史，审查范围为 `bf8e49f3fb9f720e5aec4ccda45c097e08e9d1bb..b7b3b462a798e5045674d8225cb37ba85d040d92`。
两仓历史不同，按功能适配。保留 WezTerm 的 `windows-sys 0.61.2` 与 `pseudocon.rs` 命名。

| 参考提交 | 本仓提交 | 处理 |
| --- | --- | --- |
| a3d41bc | f2c75dd、9935c02 | 配置绝对路径、后端状态和按会话回退测试 |
| 0651535 | cafb632、d1ccd5d | 合并系统和用户环境后再展开变量，保留 PATH 顺序、原生字符串和展开上限 |
| 9f53f8f | 8447681 | 共享进程句柄，传播等待及终止错误，区分退出码 259 与运行中，异步轮询复用等待线程 |
| 55481a1 | 097db1b、3cfbb11 | 可取消的原生写入流；Unix 读端维持阻塞语义，真实 Shell 验证尺寸与退出 |
| 1ececcf | dca5caf、7cd785a | 已退出进程的重复清理成功，系统 ConPTY 初始化失败时允许重试 |
| 52aa7aa | 跳过 | 原仓的 Windows 包验证只适用于原构建，本仓另列复验命令 |
| b7b3b46 | 6b044d8、9935c02 | 按 Windows 原生架构查找宿主，验证宿主缺失、混合架构和回退 |
| 本仓调整 | 86eb798、c50a7fe | 修正进程属性缓冲区的初始化与对齐，新增三平台工作流 |

## 调用约定

- `take_writer` 和 `take_cancellable_writer` 共享一次领取机会。取消后停止写入，不自动发送 EOF。
  Windows 调用方需重复取消至写线程返回，以覆盖进入同步写调用前的竞争窗口。
- Windows 先检查系统能力。未配置时仅用系统接口，不按文件名搜索 DLL。
  随包时在第一次打开 PTY 前配置一次绝对路径。DLL 匹配应用进程，DLL 目录下的
  `<原生架构>/OpenConsole.exe` 匹配 Windows 系统，例如 ARM64 系统运行 x64 应用时查找 `arm64`。
  加载或创建失败后新终端改用系统接口，已有终端继续使用各自创建时的函数表。
- 切换主程序时锁定组织仓已验证的完整 SHA，更新消费方锁文件。
  环境传递可使用 `CommandBuilder::iter_full_env` 保留非 Unicode 数据。

## 验证

Linux x86_64、Rust 1.100.0。以下命令通过，Clippy 仍有上游风格警告。Linux 计 4 项单元测试、
1 项真实 PTY 测试和 1 项文档编译测试。Windows GNU 已编译并链接测试，macOS 已构建库并检查所有目标；
两者均未在本次 Linux 环境运行。

```sh
cargo build --locked --workspace --all-features
cargo test --locked --workspace --all-features
cargo fmt --all -- --check
cargo check --locked --all-targets --all-features
cargo clippy --locked --all-features --all-targets
cargo test --no-run --locked --all-features --target x86_64-pc-windows-gnu
cargo clippy --all-targets --locked --all-features --target x86_64-pc-windows-gnu
cargo build --locked --all-features --lib --target x86_64-pc-windows-gnu --target x86_64-apple-darwin
cargo check --locked --all-features --all-targets --target x86_64-apple-darwin
```

NyaTerm v2.1.7 临时副本以本地路径接入本仓和已迁移的 SSH、russh、russh-sftp、suppaftp。
Linux 编译 `nyaterm-transport` 成功，下列筛选命中 11 项，全部通过。仅 Windows 启用的启动回滚和
满管道分离关闭用例需另行运行。

```sh
cargo build -p nyaterm-transport
cargo test --locked -p nyaterm-transport --lib -- tests::local_ tests::detached_local_close tests::paced_pty tests::queued_transport_writer
```

三平台工作流默认运行无需外部包的测试，尚未在远端执行。Windows 的默认测试覆盖系统后端、
缺失和损坏的 DLL 以及模拟创建失败。另在 Windows 上准备完整发布包，按实际路径运行以下
PowerShell 命令，检查完整包、缺宿主、仅原生宿主、仅其他架构宿主四种情况：

```powershell
$env:ZZCLAWTERM_CONPTY_TEST_DLL = 'C:\package\conpty\x64\conpty.dll'
cargo test --locked --all-features --test conpty_backend -- --ignored --exact conpty_backend_cases
```

## 后续同步

按上面的过滤步骤更新 `main`，保留独立工作区配置并核对目录树。再将 `zzclawterm` 的补丁
逐项变基到新基线，移除上游已覆盖的改动。重点复核写入取消、环境展开、Windows 绑定与
宿主目录约定。更新本表映射，完成三平台验证和消费方联调后，再调整主程序锁定版本。

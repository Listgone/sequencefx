# 版本与发布

## 版本规则

- 初始版本为 `0.1.0`。
- 后续每个有效修改批次递增一个补丁版本，依次为 `0.1.1` 至 `0.1.10`。
- 同一批次中的反复修正、界面调整和缺陷回归合并进同一个版本，不按提交次数或单次修复递增。
- `0.1.10` 之后不继续创建 `0.1.11`；下一阶段版本另行规划并确认。

版本号的唯一来源是根目录 `Cargo.toml` 的 `[workspace.package].version`。打包脚本和标签均从该版本生成。

## 发布检查

1. 更新 `Cargo.toml` 版本并执行 `cargo check --workspace` 更新锁文件。
2. 在 `CHANGELOG.md` 增加该版本的软件变更。
3. 运行 `cargo test -p sequencefx-core`。
4. 运行 `scripts\build.ps1`、`scripts\package.ps1 -SkipBuild` 和 `scripts\measure.ps1`。
5. 提交版本变更，创建与版本一致的标签，例如 `v0.1.1`。
6. 推送标签后由 GitHub Actions 构建并发布 Windows 包；也可手动运行 `gh release create` 上传发行包。

发行附件包括：

- `SequenceFX.exe`
- `SequenceFX-<version>-win64.zip`

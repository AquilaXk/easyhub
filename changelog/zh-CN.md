# 更新日志

重要变更按时间倒序排列。当“Unreleased”部分为空时，Deploy 流水线会拒绝发布，并在发布时为该部分标注发布的版本号。

## Unreleased

## v0.1.0 - 2026-12-04

- Chrome 密码现在通过一个引导流程导入：先直接读取能读取的部分（Windows、macOS），再打开 Chrome 导出页，在下载文件夹中找到导出的 CSV，导入后删除。也支持 Firefox、Bitwarden、1Password 和 LastPass 的导出文件。与已保存密码不同的条目会等待你的选择，导入可以撤销。已移除 Cookie 导入。

EasyHub 的首个版本，派生自 mixdog。来源与许可证署名见 `NOTICE.md`。

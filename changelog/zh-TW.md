# 更新日誌

重要變更，由新到舊排列。Deploy 流程在 Unreleased 區段為空時會拒絕發布，並在發布時為該區段標上發布版本。

## Unreleased

## v0.1.0 - 2026-12-04

- Chrome 密碼現在以單一引導流程匯入：先直接讀取能讀的部分（Windows、macOS），再開啟 Chrome 匯出頁面，在下載資料夾找到匯出的 CSV，匯入後刪除。也支援 Firefox、Bitwarden、1Password 與 LastPass 的匯出檔。與已儲存密碼不同的項目會等你選擇，匯入可以復原。已移除 Cookie 匯入。

EasyHub 的首個版本，衍生自 mixdog。來源與授權標示請見 `NOTICE.md`。

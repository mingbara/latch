# Latch 開發指引

## 工作依據

- 開工前閱讀 [實作規格](docs/spec.md) 與 [開發交接](docs/development.md)，並檢查現有 Cargo 設定及 migration。依規格第 7 節分階段交付。
- 開發前必讀 [rust-async-patterns](.agents/skills/rust-async-patterns/SKILL.md)、[rust-best-practices](.agents/skills/rust-best-practices/SKILL.md) 及 [rust-skills](.agents/skills/rust-skills/SKILL.md)。依變更範圍讀取相關規則與參考資料。新工作目錄的安裝方式見開發交接。
- 審查前必讀 [rust-review](.agents/skills/rust-review/SKILL.md) 及 [rust-skills](.agents/skills/rust-skills/SKILL.md)，按適用規則檢查變更。

## 模組設計與架構審查

- 新增或修改 Rust 項目時同步維護英文 rustdoc，涵蓋公開與私有實作。以 `//!` 說明模組職責，以 `///` 說明型別、欄位、列舉成員、trait、impl、函式與方法的用途。按需交代前置條件、副作用、失敗情境和交易責任。測試輔助函式也要說明，測試名稱已說明行為時可省略重複註解。
- 審查時核對 rustdoc 與實作，依[規格第 7 節](docs/spec.md#設定與品質檢查)驗證文件連結及範例。

- 依[規格第 2 節](docs/spec.md#2-程式邊界)按功能分檔。業務型別放在所屬模組的 `model.rs`，HTTP DTO 放在 `dto.rs`，業務錯誤放在模組的 `error.rs`。純規則、用例編排、HTTP 與資料庫操作分開維護。按實際需要建立檔案。
- 每次 review 同時審查程式與架構。依[架構審查清單](docs/spec.md#每次變更的架構審查)追蹤受影響的用例，核對實際依賴、資料擁有權、交易及錯誤邊界。
- 每次 review 必須逐項檢查**單一職責、累積複雜度、依賴方向、重複知識、變更成本、全局架構**。從本次差異延伸到受影響的完整模組、呼叫端與組裝層。以職責和變更原因判斷是否需要拆分，不設檔案行數門檻。
- 主動指出審查範圍內的既有問題，區分本次新增、加劇及原已存在的風險。對尚未核對的項目標明原因，不得將未檢查的範圍列為通過。
- 審查結果單列「架構審查」，說明檢查範圍、依據及結論。發現問題時列出檔案與行號、影響和修正建議。即使沒有問題，也要記錄核對過的邊界。里程碑交接記錄結論、修正及未解風險。

## 分工與驗收

- 由 `gpt-6.3-astra`（`medium`）負責設計、審查與驗收，並將實作委派給 `gpt-6.2-sol`。委派時交代範圍、依賴邊界、測試與驗收條件。
- 每個里程碑補齊對應測試。純規則使用單元測試，資料庫一致性、交易及 HTTP 契約使用真實 PostgreSQL 整合測試。測試只使用專用測試資料庫。
- Rust 專案建立後，每個里程碑執行 `cargo fmt --all -- --check`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo test --all-targets` 及本階段的驗收步驟。記錄實際結果及任何受阻的驗證。
- 通過審查與驗收後，每個里程碑建立英文的多行 Conventional Commit。首行使用 `type(scope): summary`，空一行後用內文記錄主要變更、理由與驗證結果。

## 接續工作

[開發交接](docs/development.md) 隨工作持續更新。開工、完成可驗證的子工作、確認重要決策、遇到阻礙及完成階段驗收時，更新已完成事項、待辦、決策、工作紀錄、下一步及驗證結果。保留實際指令與結果，方便下一位接手者續做。

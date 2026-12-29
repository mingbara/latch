# Latch 後端開發指引

本指引補充[根目錄開發指引](../AGENTS.md)，適用於 `backend/`、`docs/backend/` 及 `contracts/`。

## 工作依據

- 開工前閱讀 [實作規格](../docs/backend/spec.md) 與 [開發交接](../docs/backend/development.md)，並檢查現有 Cargo 設定及 migration。依規格第 7 節分階段交付。
- 開發前必讀 [rust-async-patterns](../.agents/skills/rust-async-patterns/SKILL.md)、[rust-best-practices](../.agents/skills/rust-best-practices/SKILL.md) 及 [rust-skills](../.agents/skills/rust-skills/SKILL.md)。依變更範圍讀取相關規則與參考資料。新工作目錄的安裝方式見開發交接。
- 審查前必讀 [rust-review](../.agents/skills/rust-review/SKILL.md) 及 [rust-skills](../.agents/skills/rust-skills/SKILL.md)，按適用規則檢查變更。

## 模組設計與架構審查

- 新增或修改 Rust 項目時同步維護英文 rustdoc，涵蓋公開與私有實作。以 `//!` 說明模組職責，以 `///` 說明型別、欄位、列舉成員、trait、impl、函式與方法的用途。按需交代前置條件、副作用、失敗情境和交易責任。測試輔助函式也要說明，測試名稱已說明行為時可省略重複註解。
- 審查時核對 rustdoc 與實作，依[規格第 7 節](../docs/backend/spec.md#設定與品質檢查)驗證文件連結及範例。
- 依[規格第 2 節](../docs/backend/spec.md#2-程式邊界)按功能分檔。業務型別放在所屬模組的 `model.rs`，HTTP DTO 放在 `dto.rs`，業務錯誤放在模組的 `error.rs`。純規則、用例編排、HTTP 與資料庫操作分開維護。按實際需要建立檔案。
- 依[架構審查清單](../docs/backend/spec.md#每次變更的架構審查)追蹤受影響的後端用例。

## 驗收與契約

- 純規則使用單元測試，資料庫一致性、交易及 HTTP 契約使用真實 PostgreSQL 整合測試。測試只使用專用測試資料庫。
- 每個里程碑在 `backend/` 執行 `cargo fmt --all -- --check`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo test --all-targets` 及本階段的驗收步驟。記錄實際結果及任何受阻的驗證。
- 變更 HTTP 契約時，從 `backend/` 執行 `cargo run --locked --example export_openapi > ../contracts/openapi.json` 重新產生[共用快照](../contracts/openapi.json)。依[OpenAPI 驗收](../docs/backend/spec.md#openapi-驗收)核對契約。

## 接續工作

依根目錄的交接規則更新[後端開發交接](../docs/backend/development.md)。

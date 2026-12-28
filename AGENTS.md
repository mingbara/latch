# Latch 開發指引

## 工作依據

- 開工前閱讀 [實作規格](docs/spec.md) 與 [開發交接](docs/development.md)，並檢查現有 Cargo 設定及 migration。依規格第 7 節分階段交付。
- 開發前必讀 [rust-async-patterns](.agents/skills/rust-async-patterns/SKILL.md)、[rust-best-practices](.agents/skills/rust-best-practices/SKILL.md) 及 [rust-skills](.agents/skills/rust-skills/SKILL.md)。依變更範圍讀取相關規則與參考資料。新工作目錄的安裝方式見開發交接。
- 審查前必讀 [rust-review](.agents/skills/rust-review/SKILL.md) 及 [rust-skills](.agents/skills/rust-skills/SKILL.md)，按適用規則檢查變更。

## 分工與驗收

- 由 `gpt-6.3-astra`（`medium`）負責設計、審查與驗收，並將實作委派給 `gpt-6.2-sol`。委派時交代範圍、依賴邊界、測試與驗收條件。
- 每個里程碑補齊對應測試。純規則使用單元測試，資料庫一致性、交易及 HTTP 契約使用真實 PostgreSQL 整合測試。測試只使用專用測試資料庫。
- Rust 專案建立後，每個里程碑執行 `cargo fmt --all -- --check`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo test --all-targets` 及本階段的驗收步驟。記錄實際結果及任何受阻的驗證。
- 通過審查與驗收後，每個里程碑建立英文的多行 Conventional Commit。首行使用 `type(scope): summary`，空一行後用內文記錄主要變更、理由與驗證結果。

## 接續工作

[開發交接](docs/development.md) 隨工作持續更新。開工、完成可驗證的子工作、確認重要決策、遇到阻礙及完成階段驗收時，更新已完成事項、待辦、決策、工作紀錄、下一步及驗證結果。保留實際指令與結果，方便下一位接手者續做。

# Latch 開發交接

規格與驗收依 [docs/spec.md](spec.md)。本文件記錄實際進度，接手時先核對「下一步」及「驗證結果」。

## 已完成

- 已補齊公開與私有項目的英文 rustdoc。[README 閱讀指南](../README.md#閱讀英文-rustdoc)從註冊範例說明如何追蹤 Model、trait、實作和錯誤轉換。

- 註冊流程已按職責拆分 `auth/model.rs`、`dto.rs`、`error.rs` 與 `policy.rs`，User 移至 `users/model.rs`。開發指引已將架構審查納入每次 review。

- 建立分階段開發、審查、測試、提交與交接規則。
- 追蹤技能來源及版本鎖定檔 `skills-lock.json`，提供新工作目錄的安裝方式。
- 建立單一 `latch` package、`server`、設定驗證、PgPool、HTTP 錯誤、請求追蹤與限時關閉。完成五張業務表、固定種子、Session schema 初始化與唯讀檢查。`bootstrap-admin` 暫時拒絕執行。
- 完成 `POST /auth/register`。只接受 email、password，檢查 Origin、CSRF 與 JSON，正規化 ASCII Email，保留密碼空白，使用 Argon2id。帳號及預設 User 角色原子寫入。成功回 201，重複信箱回 409，不建立 Session。

## 待辦

- [ ] 階段 3：實作 Session 登入、登出、Me、改密碼、期限及請求防護。
- [ ] 階段 4：實作管理員初始化、即時權限判定與讀取 API。
- [ ] 階段 5：實作管理 API、角色及權限替換、帳號啟停與最後一位管理員保護。

## 決策

- Rustdoc 使用英文，專案指引與交接維持繁體中文。新增或修改程式時同步維護說明，依[第 7 節](spec.md#設定與品質檢查)檢查私有項目、文件連結和範例。階段 3 起沿用這些檢查。

- 業務型別依功能獨立放在 model.rs，業務錯誤集中於各模組的 error.rs，共用 HTTP 錯誤格式留在 src/error.rs。依[架構審查清單](spec.md#每次變更的架構審查)檢查實際的依賴與失敗路徑，按需建檔。

- 階段 2 設定 `HASH_CONCURRENCY` 預設 2，允許 1–32。blocking 工作持有許可直到運算結束，容量用完回 503。註冊 body 上限 16 KiB。交易共用 HTTP 截止時間並預留 100 ms 回應，已回滾的 40001、40P01 最多重試兩次，提交結果不明記錄 outcome_unknown 並拒絕重播。

- 階段 1 以 SQLx 0.8.6 內嵌業務 migration，Session 表由 tower-sessions-sqlx-store 0.15.1 初始化。開發啟動自動處理兩者，正式部署先以 migration 帳號執行 `server --migrate`，API 帳號只檢查 schema。管理員提升留到階段 4。

- 全新專案直接使用 `users.auth_version`，按規格分配資料擁有權。應用服務依賴窄 port 與純 Rust 規則，PostgreSQL adapter 負責交易與鎖定，Axum 邊界負責 HTTP 與身分整合，`app` 負責組裝。
- 技能內容以鎖定的上游版本安裝到被忽略的本機目錄。版控只保留技能來源及版本，不包含上游工作流程或測試資料。

## 工作紀錄

- 2026-12-28　**架構審查通過**。對照 `addcf88`，從設定載入、啟動到註冊的 DTO、Model、policy、service 及 `RegistrationStore`，確認 users 和 roles 共用交易、HTTP 錯誤轉換與關閉流程均未改動。複核已修正的提交結果不明說明，保證範圍限於伺服器的自動重試。確認 auth → http → register 的產出頁面可導覽。

- 2026-12-28　補寫英文 rustdoc，範圍含程式入口、公開 API、私有模組和測試輔助函式。以註冊流程核對文件與程式的依賴、交易及錯誤邊界，維持階段 2 的行為。

- 2026-12-28　**架構審查通過**。比對 `0c43de7` 的註冊流程，初審發現 HTTP 直接建立 PostgreSQL adapter 和雜湊器，已移至 `src/app.rs`。複核確認 `RegistrationRequest` 經 `TryFrom` 產生合法命令，核心無框架依賴，users 和 roles 仍共用同一筆交易，HTTP 錯誤映射與公開欄位維持原契約。未發現未解決的架構問題。

- 2026-12-28　階段 3 前先整理註冊模組。將業務型別、DTO、業務錯誤和純規則分檔，維持 HTTP、資料庫契約及現有測試覆蓋。同步更新開發指引與架構驗收方式。

- 2026-12-28　階段 2 通過 Astra 複核。註冊 DTO 拒絕位置陣列、重複與未知欄位。預設角色寫入檢查受影響列數，觸發器靜默略過亦回滾。整合測試已抽出 `tests/common` 隔離資料庫工具。

- 2026-12-28　階段 2 開工。保留既有 schema，auth 編排交易外雜湊與原子註冊，users 與 roles 各自擁有寫入 SQL。註冊先套用 Origin 與 CSRF 檢查，按第 7 節在階段 3 加入限流。另建專用的 latch_register_test 驗收庫。

- 2026-12-28　階段 1 通過 Astra 複核和驗收。限制日誌來源至 latch 與 server，修正 SQLx 未知參數出現在輸出的問題。已停止本次臨時 PostgreSQL 及 Compose 測試服務。

- 2026-12-28　階段 1 實測通過空庫與重啟。審查發現 SQLx 在解析未知連線參數時會記錄參數值，已用假值重現，交由應用程式端限制日誌來源並加回歸測試。

- 2026-12-28　階段 1 開工。工作區已有未提交的 Cargo、Axum /ready、Docker Compose、Nix 開發環境，尚無 migration。沿用既有骨架，在 /tmp 建立隔離的 PostgreSQL 17 測試叢集。

- 2026-12-28　第一個里程碑（開發指引與交接流程）由 Astra 審查並驗收。確認工作依據、模型分工、階段驗收與技能版本鎖定方式。

## 下一步

1. 階段 3 依規格第 2.1、5、6、7 節整合 tower-sessions，實作登入、CurrentUser、Me、登出及修改密碼。驗證 Cookie 輪換、登入版本及期限，確認並行續期不會重建已撤銷的 Session。
2. 依第 2 節分檔，共用註冊與登入的 Email 正規化、雜湊許可與請求防護。將 Origin、CSRF、no-store 套用到對應路由，註冊與登入須在雜湊前限流。確認移除或過期的 Session 會被拒絕並安排清理。
3. 用專用測試庫跑第 7 節冒煙及並行測試，驗證登入失敗不洩漏帳號狀態、改密碼後多裝置舊 Cookie 無效。管理員提升仍留階段 4。

## 驗證結果

- 2026-12-28　英文 rustdoc 初次嚴格建置發現 `ServerError` 和 `ConfigError` 成員缺少文件，補齊後 `RUSTDOCFLAGS="-D warnings -D missing_docs" cargo doc --no-deps` 及加上 `--document-private-items` 的版本均通過。`cargo clippy --lib --bins -- -D clippy::missing_docs_in_private_items`、`cargo fmt --all -- --check`、`cargo clippy --all-targets --all-features -- -D warnings` 通過。`cargo test --all-targets` 通過 14 個單元測試與 9 個整合測試，使用隔離 PostgreSQL 17。`cargo test --doc` 通過 1 個 `app::router` 範例。

- 2026-12-28　分檔重構後 `cargo fmt --all -- --check`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo test --all-targets`、`cargo doc --no-deps --quiet` 通過。14 個單元測試與 9 個整合測試全過，資料庫測試使用本機隔離 PostgreSQL 17。未變更 migration。

- 2026-12-28　階段 2 的 `docker compose --profile test run --rm --build tests` 使用獨立專案 latch-phase2-58461，取消主機埠映射。Rust 1.94 與 PostgreSQL 17 通過 23 項測試，以唯讀掛載最新 src、tests 再跑 `cargo test --locked --all-targets` 亦全過。已關閉兩套測試服務。

- 2026-12-28　階段 2 的 `cargo fmt --all -- --check`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo test --all-targets`、`cargo doc --no-deps --quiet` 通過。14 個單元與 9 個整合測試全過，包含真實 PostgreSQL 觸發器注入 40001、重試上限、角色寫入失敗與回滾。提交時斷線使用單元測試模擬。
- 2026-12-28　`cargo build --locked --bins` 後以 `APP_ENV=production RUST_LOG=trace target/debug/server` 連至獨立 latch_register_test，執行帳號僅有 USAGE、SELECT 及 users、user_roles 的 INSERT。Python HTTPConnection 並行送同一信箱的大小寫變體回 201、409，僅一個 User，未發 Cookie，日誌沒有測試信箱、密碼、Cookie、PHC 或連線字串。另以 `LOCK TABLE user_roles IN ACCESS EXCLUSIVE MODE` 阻擋寫入，回 503，未留帳號，釋放鎖後回 201。`HASH_CONCURRENCY=1` 並行回 201、503，完成後重送回 409。

- 2026-12-28　`cargo fmt --all -- --check`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo test --all-targets`、`cargo doc --no-deps --quiet` 通過。10 項測試涵蓋設定、空庫重啟、資料約束、HTTP 錯誤、連線池耗盡與恢復、日誌防洩漏。
- 2026-12-28　Compose 測試使用專案名 `latch-phase1-58461` 及 override 取消 test-db 主機埠映射。首次建置發現 oneshot 型別推導錯誤，明定 `()` 後 `docker compose --profile test run --rm --build tests` 通過。日誌修正後以 `run --rm -v "$PWD/src:/app/src:ro" -v "$PWD/tests:/app/tests:ro" tests cargo test --locked --all-targets` 在 Rust 1.94 容器重測，10 項全過。

- 2026-12-28　專用空庫執行 `APP_ENV=production target/debug/server` 失敗，`cargo sqlx migrate run` 後仍因缺 Session 表拒絕啟動。`target/debug/server --migrate` 後改用僅有 USAGE 與 SELECT 的測試帳號，`curl -i http://127.0.0.1:58462/ready` 回 200。另以 development 連獨立空庫連續啟動兩次，均回 200，SIGTERM 正常退出。查詢角色關聯確認 User 0、Admin 8。

- 2026-12-28　透過 `nix develop` 取得 Cargo 1.99.0、PostgreSQL 17.12 與 SQLx CLI 0.9.1。`docker compose --profile test config --quiet` 通過。測試叢集只監聽 loopback，獨立於 Compose 開發資料。

- 2026-12-28　`git diff --cached --check` 通過。文件連結與本機技能檔案已核對，`skills-lock.json` 可解析，技能安裝程式通過 Python 語法檢查。尚未在全新工作目錄執行需連線的技能安裝。Rust 與 PostgreSQL 驗收留待後續里程碑。

## 新工作目錄安裝技能

從專案根目錄執行。此指令需要 `git`、`python3` 和 GitHub 存取權。它會依 `skills-lock.json` 取得指定 commit，只安裝缺少 `SKILL.md` 的技能。已安裝的技能保留原樣。若要同步已存在的技能，先移走對應目錄再執行。

```bash
python3 - <<'PY'
import json
import shutil
import subprocess
import tempfile
from pathlib import Path

lock = json.loads(Path("skills-lock.json").read_text(encoding="utf-8"))
for name, entry in lock["skills"].items():
    destination = Path(".agents/skills") / name
    if destination.exists():
        if not (destination / "SKILL.md").is_file():
            raise SystemExit(f"Incomplete skill directory: {destination}")
        continue
    with tempfile.TemporaryDirectory() as directory:
        checkout = Path(directory) / "source"
        subprocess.run(
            ["git", "clone", "--no-checkout", f"https://github.com/{entry['source']}.git", checkout],
            check=True,
        )
        subprocess.run(
            ["git", "-C", checkout, "checkout", "--detach", entry["commit"]],
            check=True,
        )
        source = checkout / Path(entry["skillPath"]).parent
        if not (source / "SKILL.md").is_file():
            raise SystemExit(f"Missing SKILL.md for {name} at {entry['commit']}")
        shutil.copytree(source, destination, ignore=shutil.ignore_patterns(".git"))
PY
```

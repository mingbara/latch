# Latch 開發交接

規格與驗收依 [docs/spec.md](spec.md)。本文件記錄實際進度，接手時先核對「下一步」及「驗證結果」。

## 已完成

- 建立分階段開發、審查、測試、提交與交接規則。
- 追蹤技能來源及版本鎖定檔 `skills-lock.json`，提供新工作目錄的安裝方式。
- 建立單一 `latch` package、`server`、設定驗證、PgPool、HTTP 錯誤、請求追蹤與限時關閉。完成五張業務表、固定種子、Session schema 初始化與唯讀檢查。`bootstrap-admin` 暫時拒絕執行。

## 待辦

- [ ] 階段 2：實作註冊、密碼雜湊與預設角色的原子寫入，驗證重複註冊與回滾。
- [ ] 階段 3：實作 Session 登入、登出、Me、改密碼、期限及請求防護。
- [ ] 階段 4：實作管理員初始化、即時權限判定與讀取 API。
- [ ] 階段 5：實作管理 API、角色及權限替換、帳號啟停與最後一位管理員保護。

## 決策

- 階段 1 以 SQLx 0.8.6 內嵌業務 migration，Session 表由 tower-sessions-sqlx-store 0.15.1 初始化。開發啟動自動處理兩者，正式部署先以 migration 帳號執行 `server --migrate`，API 帳號只檢查 schema。管理員提升留到階段 4。

- 全新專案直接使用 `users.auth_version`，按規格分配資料擁有權。應用服務依賴窄 port 與純 Rust 規則，PostgreSQL adapter 負責交易與鎖定，Axum 邊界負責 HTTP 與身分整合，`app` 負責組裝。
- 技能內容以鎖定的上游版本安裝到被忽略的本機目錄。版控只保留技能來源及版本，不包含上游工作流程或測試資料。

## 工作紀錄

- 2026-12-28　階段 1 通過 Astra 複核和驗收。限制日誌來源至 latch 與 server，修正 SQLx 未知參數出現在輸出的問題。已停止本次臨時 PostgreSQL 及 Compose 測試服務。

- 2026-12-28　階段 1 實測通過空庫與重啟。審查發現 SQLx 在解析未知連線參數時會記錄參數值，已用假值重現，交由應用程式端限制日誌來源並加回歸測試。

- 2026-12-28　階段 1 開工。工作區已有未提交的 Cargo、Axum /ready、Docker Compose、Nix 開發環境，尚無 migration。沿用既有骨架，在 /tmp 建立隔離的 PostgreSQL 17 測試叢集。

- 2026-12-28　第一個里程碑（開發指引與交接流程）由 Astra 審查並驗收。確認工作依據、模型分工、階段驗收與技能版本鎖定方式。

## 下一步

1. 階段 2 依規格第 2、3、5、6、7 節實作 `POST /auth/register`。輸入拒絕未知欄位，正規化 ASCII Email，密碼保留空白，使用有限並行的 Argon2id。
2. 雜湊在交易外完成。auth 的註冊 adapter 在同一交易內呼叫 users 建立帳號及 roles 指派 User，沿用 `roles::USER_ROLE_ID`。
3. 測試失敗 port、並行重複註冊只有一次 201、角色寫入失敗整筆回滾。沿用 `tests/database.rs` 的隔離方式，測試帳號需有 CREATEDB。

## 驗證結果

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

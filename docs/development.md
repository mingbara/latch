# Latch 開發交接

規格與驗收依 [docs/spec.md](spec.md)。本文件記錄實際進度，接手時先核對「下一步」及「驗證結果」。

## 已完成

- 建立分階段開發、審查、測試、提交與交接規則。
- 追蹤技能來源及版本鎖定檔 `skills-lock.json`，提供新工作目錄的安裝方式。

## 待辦

- [ ] 階段 1：建立單一 `latch` Cargo package、`server` 與 `bootstrap-admin` 執行檔。完成設定驗證、PgPool、HTTP 錯誤與請求追蹤、業務 schema 與固定種子、Session 表初始化，驗證空庫啟動及重啟。
- [ ] 階段 2：實作註冊、密碼雜湊與預設角色的原子寫入，驗證重複註冊與回滾。
- [ ] 階段 3：實作 Session 登入、登出、Me、改密碼、期限及請求防護。
- [ ] 階段 4：實作管理員初始化、即時權限判定與讀取 API。
- [ ] 階段 5：實作管理 API、角色及權限替換、帳號啟停與最後一位管理員保護。

## 決策

- 全新專案直接使用 `users.auth_version`，按規格分配資料擁有權。應用服務依賴窄 port 與純 Rust 規則，PostgreSQL adapter 負責交易與鎖定，Axum 邊界負責 HTTP 與身分整合，`app` 負責組裝。
- 技能內容以鎖定的上游版本安裝到被忽略的本機目錄。版控只保留技能來源及版本，不包含上游工作流程或測試資料。

## 工作紀錄

- 2026-12-28　第一個里程碑（開發指引與交接流程）由 Astra 審查並驗收。確認工作依據、模型分工、階段驗收與技能版本鎖定方式。

## 下一步

1. 閱讀開發技能與規格第 2、3、5、7 節，確認 Cargo 工具鏈與 PostgreSQL 可用性。
2. 依第 7 節實作基礎階段並加上空庫及重啟測試。
3. 將驗證指令與實際結果補入本文件，再交付審查。

## 驗證結果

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

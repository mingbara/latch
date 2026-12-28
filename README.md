# Latch

目前提供[實作規格](docs/spec.md)第 3 階段的註冊、登入、登出、個人資料、改密碼與請求防護，以及 `GET /ready` 和需要 `users.read` 的 `GET /users`。管理員初始化及其他管理功能仍在開發中。

開發流程與接續工作記錄在專案指引與交接文件。[開發指引](AGENTS.md)、[開發交接](docs/development.md)

## 閱讀英文 Rustdoc

在專案根目錄執行下列指令。產生文件不需要啟動 PostgreSQL。NixOS 使用者可先執行 `nix develop`。

```bash
cargo doc --no-deps --document-private-items --open
```

瀏覽器會開啟 `target/doc/latch/index.html`。`--document-private-items` 會把內部模組一起列出。從首頁的 **Following a registration** 開始，依序搜尋下列項目。點選 **Source** 可對照實作。

| 想了解的問題 | Rustdoc 閱讀順序 |
|---|---|
| 請求如何變成合法的註冊資料？ | `auth::http::register` → `RegistrationRequest` → `Registration::new` → `auth::policy` |
| 誰負責雜湊密碼和寫入帳號？ | `auth::service::register` → `PasswordHasher::hash` → `RegistrationStore` |
| 帳號和角色如何一起提交？ | `PgRegistration::register_once` → `users::postgres::insert` → `roles::postgres::assign_default_role` |
| 哪些資料與錯誤會回到用戶端？ | `User` → `UserResponse`，以及 `RegistrationError` → `HttpError` 的 `From` 實作 |

## 用 Docker Compose 啟動

需安裝 Docker Engine 或 Docker Desktop，以及支援 BuildKit 的 Docker Compose v2 或更新版本。先啟動 Docker daemon，確認目前的使用者可以執行 `docker info`。在 NixOS 上，Docker daemon 由系統啟用，設定項目為 `virtualisation.docker.enable`。從專案根目錄執行：

```bash
docker compose up -d --build app
curl --fail --retry 10 --retry-connrefused --retry-delay 1 http://127.0.0.1:3000/ready
```

PostgreSQL 首次啟動時會在 `pgdata` 卷建立開發庫 `latch`。資料庫能執行查詢後，Compose 才會啟動 API。API 在容器內監聽 `0.0.0.0:3000`，使用服務名稱 `db` 連線。主機透過 `127.0.0.1:3000` 存取 API，透過 `127.0.0.1:5432` 存取開發庫。

`GET /ready` 成功時回傳 HTTP 200，資料庫暫時無法查詢時回傳 HTTP 503。可在開發環境重複驗證資料庫中斷與恢復：

```bash
docker compose stop db
curl -sS -o /dev/null -w '%{http_code}\n' http://127.0.0.1:3000/ready
docker compose up -d --wait db
curl --fail --retry 10 --retry-delay 1 http://127.0.0.1:3000/ready
```

停止服務時執行 `docker compose down`，開發資料會保留在 `pgdata` 卷。

## 註冊一般帳號

使用本機開發設定及新的測試信箱執行。若調整過 `APP_ORIGIN`，請一併更新 Origin 標頭。

```bash
curl -i http://127.0.0.1:3000/auth/register \
  -H 'Origin: http://127.0.0.1:3000' \
  -H 'X-CSRF-Protection: 1' \
  -H 'Content-Type: application/json' \
  -d '{"email":"reader@example.test","password":"local-only-example-1234"}'
```

成功回傳 201 與帳號的 `id`、`email`、`is_active`、`created_at`、`updated_at`。系統只指派 User 角色，註冊後不會自動登入。請保留回應中的 UUID，日後可用於本機管理員初始化。

Email 去除前後空白並轉為小寫，同一信箱再次註冊回傳 409。密碼長度為 15 至 128 個 Unicode 字元，包含前後空白。請求只能包含範例中的兩個欄位，夾帶 `role_ids` 會回傳 422。

`HASH_CONCURRENCY` 控制每個程序同時執行的密碼雜湊數，預設為 2，可設為 1 至 32。每次 Argon2id 運算的記憶體參數為 19 MiB，請依 CPU 和記憶體預算調整後重啟。所有名額都在使用時回傳 503。

## 登入與撤銷

在 Bash 中沿用上方註冊的測試帳號。下列指令刻意保留登入時的 Cookie，確認伺服器在登出後會拒絕同一份憑證。

```bash
base=http://127.0.0.1:3000
jar=$(mktemp)
headers=(-H "Origin: $base" -H 'X-CSRF-Protection: 1' -H 'Content-Type: application/json')
curl -i "${headers[@]}" -c "$jar" -d '{"email":"reader@example.test","password":"local-only-example-1234"}' "$base/auth/login"
curl -i -b "$jar" "$base/auth/me"     # 200
curl -i -b "$jar" "$base/users"       # 403
curl -i "${headers[@]}" -b "$jar" -X POST "$base/auth/logout"  # 204
curl -i -b "$jar" "$base/auth/me"     # 401
rm -f "$jar"
```

登入與 `GET /auth/me` 回傳公開帳號欄位及當下的角色和權限名稱。Session 閒置滿 24 小時或登入滿 7 天即失效。登出只影響目前裝置。已登入時可用相同標頭及 Cookie 呼叫 `PUT /auth/password`，傳入 `current_password` 與 `new_password`。成功回傳 204，所有裝置都要重新登入。

註冊與登入共用每個來源 IP 每分鐘 30 次的額度，登入另限制每個正規化信箱每分鐘 10 次。收到 429 時依 `Retry-After` 等待。限流以單一程序為單位，來源取自直接連線的位址。經反向代理時，同一代理後的用戶會共用 IP 額度。

## 執行測試

```bash
docker compose --profile test run --rm --build tests
docker compose --profile test stop test-db
```

`tests` 透過 `TEST_DATABASE_URL` 連線到獨立的 PostgreSQL 資料庫 `latch_test`，並執行 `cargo test --locked --all-targets`。測試庫使用獨立網路與記憶體儲存，停止 `test-db` 後資料即清除。若自行提供測試叢集，測試帳號需要 `CREATEDB`，以便建立獨立的隨機空庫。請勿使用開發庫或正式庫。

## 在主機上執行 Cargo

需安裝 Rust 1.94 或更新版本。在 NixOS 上，從專案根目錄執行 `nix develop` 進入開發環境。先準備環境變數和資料庫：

```bash
test -f .env || cp .env.example .env
set -a
. ./.env
set +a
docker compose --profile test up -d --wait db test-db
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets
cargo run --locked --bin server
```

範例中的連線字串供主機上的 Cargo 使用。主機上的測試庫位址為 `127.0.0.1:5433`。若已由 Compose 啟動 `app`，先執行 `docker compose stop app`，即可在主機使用相同的 API 連接埠。範例密碼僅供本機開發。

## 初始化資料庫

`APP_ENV=development` 時，啟動會先套用內嵌的 SQLx migration，再由 `tower-sessions-sqlx-store` 初始化 Session 表。首次執行建立 User、Admin 與八個權限，重啟保留既有資料。若使用自行管理的 PostgreSQL，先用 `createdb latch` 建立專用開發庫，並依本機帳號調整 `DATABASE_URL`。

部署時由具備建表權限的帳號設定 `DATABASE_URL` 並執行下列命令。命令完成後即退出。

```bash
cargo run --locked --bin server -- --migrate
```

若需要單獨操作業務 migration，可安裝相同版本的 SQLx CLI。下列指令只處理業務表，仍須執行上述初始化命令建立 Session 表。

```bash
cargo install sqlx-cli --version 0.8.6 --locked --no-default-features --features postgres,rustls
cargo sqlx migrate run
```

正式 API 設定 `APP_ENV=production`、`COOKIE_SECURE=true` 與完整的 HTTPS `APP_ORIGIN`（例如 `https://app.example.com`），改用受限的執行帳號連線。啟動只檢查 schema，該帳號需能讀取 `_sqlx_migrations`、業務表與 Session 表，並有相應 schema 的 `USAGE`。勿授予建表或修改權限目錄的權限。

註冊另外需要在 `users` 與 `user_roles` 上的 `INSERT` 權限。帳號及預設角色在同一筆交易中寫入，任一步驟失敗都不會留下未指派角色的帳號。

登入、續期、撤銷與過期清理需要 `tower_sessions.session` 上的 `INSERT`、`UPDATE`、`DELETE`。改密碼需要 `users` 上的 `UPDATE (password_hash, auth_version, updated_at)`。

## 第一位管理員

第 4 階段將開放 `cargo run --bin bootstrap-admin -- <user-uuid>`。目前命令會以失敗狀態退出，不會建立或提升任何帳號。

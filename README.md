# Latch

Latch 是使用 Axum 與 PostgreSQL 的帳號與角色權限 API。提供 Session 登入、[第一位管理員初始化](#第一位管理員)、角色與權限管理、帳號啟停及 `GET /ready`。完整端點見[實作規格第 6 節](docs/backend/spec.md#6-http-契約)。

後端位於 `backend/`，`frontend/` 已建立前端目錄結構。共用 OpenAPI 快照、驗證腳本和 Compose 設定位於專案根目錄的 `contracts/`、`scripts/` 和 `compose.yaml`。

開發流程與接續工作記錄在專案指引與交接文件。[開發指引](AGENTS.md)、[後端開發交接](docs/backend/development.md)

## OpenAPI 與 Swagger UI

啟動[本機開發服務](#用-docker-compose-啟動)後，以瀏覽器開啟 [Swagger UI](http://127.0.0.1:3000/swagger-ui/)。網址的協定、主機與連接埠必須符合 `APP_ORIGIN`。使用預設設定時請保留 `127.0.0.1`，換成 `localhost` 會造成來源檢查失敗。

1. 展開 `POST /auth/register`，點選 **Try it out**，填入新的測試信箱與 15 至 128 字元的測試密碼，再按 **Execute**。成功回 201。
2. 在 `POST /auth/login` 使用同一組資料登入，預期回 200。瀏覽器會保存 HttpOnly Cookie，無需在 **Authorize** 輸入憑證。
3. 執行 `GET /auth/me` 查看角色及權限。新帳號呼叫 `GET /users` 應回 403。
4. 執行 `POST /auth/logout`，保持請求內容空白。成功回 204，重試 `GET /auth/me` 應回 401。

互動請求會操作目前服務的資料庫。UI 自動為寫入請求加入 `X-CSRF-Protection: 1`。若使用其他工具，請依[註冊範例](#註冊一般帳號)提供必要標頭。只有 `APP_ENV=development` 提供 UI 與 [OpenAPI JSON](http://127.0.0.1:3000/api-docs/openapi.json)。Compose 本機設定使用開發模式。伺服器未設定 `APP_ENV` 或設為 `production` 時，文件和靜態資源均回 404。

### 匯出與核對契約

前後端共用 [contracts/openapi.json](contracts/openapi.json)。前端可直接用這份快照產生型別或 API 用戶端，無需啟動後端。它涵蓋 16 個業務操作及 `GET /ready`。依[契約規格](docs/backend/spec.md#openapi-31-契約)修改 HTTP DTO 或操作後，從專案根目錄執行下列指令。匯出不需設定環境變數或啟動 PostgreSQL。相依套件已快取時可加 `--offline`。

```bash
(cd backend && cargo run --locked --example export_openapi) > contracts/openapi.json
git diff -- contracts/openapi.json
```

若只需驗證，可在 Python 虛擬環境內執行下列檢查。以下 Bash 指令會保留現有快照，匯出失敗或內容不同都會回傳非零狀態。

```bash
set -o pipefail
(cd backend && cargo run --locked --example export_openapi) | cmp - contracts/openapi.json
python3 -m pip install openapi-spec-validator==0.7.2
python3 scripts/check_openapi.py
```

驗證器檢查 OpenAPI 3.1 結構、引用、操作清單、權限和回應。實際路由與環境隔離由[整合測試](#執行測試)驗證。

## 閱讀英文 Rustdoc

從專案根目錄開始。產生文件不需要啟動 PostgreSQL。NixOS 使用者可先在根目錄執行 `nix develop .#backend`。

```bash
cd backend
cargo doc --no-deps --document-private-items --open
```

瀏覽器會開啟 `backend/target/doc/latch/index.html`。`--document-private-items` 會把內部模組一起列出。從首頁的 **Following a registration** 開始，依序搜尋下列項目。點選 **Source** 可對照實作。

| 想了解的問題 | Rustdoc 閱讀順序 |
|---|---|
| 伺服器如何接收第一個請求？ | 從 [app::serve](backend/src/app.rs) 看依賴組裝，再看 [路由與權限](backend/src/app/router.rs) 和 [啟動與關閉](backend/src/app/server.rs) |
| 請求逾時和快取標頭在哪裡處理？ | [請求中介層](backend/src/app/middleware.rs) 設定期限與回應標頭，Handler 透過 [RequestDeadline](backend/src/request.rs) 取得同一個期限 |
| 請求如何變成合法的註冊資料？ | `auth::http::register` → `RegistrationRequest` → `Registration::new` → `auth::policy` |
| 誰負責雜湊密碼和寫入帳號？ | `auth::service::register` → `PasswordHasher` → `RegistrationStore` |
| 帳號和角色如何一起提交？ | `PgAuth::register_once` → `users::postgres::insert` → `roles::postgres::assign_default_role` |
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

`POST /auth/logout` 與 `DELETE /roles/{id}` 必須送空內容。可省略 Content-Type，若提供則限 application/json。即使只有 `{}` 也會收到 422，不會撤銷 Session 或刪除角色。

### 反向代理與登入限流

註冊與登入共用每個來源 IP 每分鐘 30 次的額度，登入另限制每個正規化信箱每分鐘 10 次。收到 429 時依 `Retry-After` 等待。每個程序分別追蹤最多 4096 個 IP 和 4096 個信箱。所有位置均被使用時，新鍵回 503，已有鍵保留原額度。

`TRUSTED_PROXY_IPS` 預設留空，此時只採用 TCP 直接連線位址，忽略轉送標頭。部署反向代理時，將它設為 API 實際看到的代理 IP，以逗號分隔，例如 `TRUSTED_PROXY_IPS=192.0.2.10,2001:db8::10`。只接受完整 IP，不接受主機名稱、連接埠或 CIDR。修改後需重啟。

受信任的代理必須移除客戶端傳入的 `X-Real-IP`，再以代理確認的來源 IP **覆寫**。請確保只有指定代理能從受信位址連入 API，避免將共用 NAT 出口列為代理。受信代理的註冊和登入請求若缺少此標頭、重複提供或值不是單一 IP，會收到 400 `invalid_client_ip`。應用不解析 `X-Forwarded-For` 代理鏈。

## 用請求識別碼排查延遲

以回應的 `X-Request-ID` 搜尋伺服器日誌中的 `request_id`。預設的 `info` 層級會記錄成功與失敗事件。以管理員讀取 `GET /users` 為例，依序查看 `users.is_current`、`permissions.allows`、`authorize` 和 `users.page`。權限查詢成功只表示資料庫回應正常，是否放行以 `authorize` 的 `allowed` 為準。

業務讀取的 `pool_wait_ms` 是取得連線的耗時，`query_ms` 是取得連線後執行查詢與解碼的耗時，兩者都保留小數。分頁的 `query_ms` 涵蓋同一筆唯讀交易中的總數與資料查詢。失敗時依 `error_code` 區分原因。

| 代碼 | 判讀 |
|---|---|
| `pool_timeout` | 取得連線逾時，查詢尚未開始，`query_ms` 為 0 |
| `query_canceled` | PostgreSQL 取消查詢，可能是 statement_timeout 或外部取消 |
| `lock_timeout` | 目前的讀取查詢等待鎖逾時 |
| `connection`、`decode`、`sql_error` | 連線故障、欄位解碼失敗、其他資料庫錯誤 |

登入或註冊變慢時，查看 `verify_password` 或 `hash_password`。工作開始時的 `in_flight` 包含已取得名額的排隊和執行中工作，`concurrency_limit` 是程序上限。`queue_duration_ms` 計算送出工作到 blocking worker 開始執行的時間。名額用盡時立即拒絕，記錄 `capacity_unavailable`。

| 想排查的階段 | 日誌中的 operation 與欄位 |
|---|---|
| Session 儲存 | `session.create`、`session.load`、`session.delete` 的 `duration_ms` 包含取連線。儲存套件只提供編碼、解碼或後端錯誤分類 |
| Session 續期 | `session.renew` 的 `pool_wait_ms`、`query_ms` 分別計算取連線與條件更新 |
| 寫入交易 | `database.write_acquire` 和 `database.write_begin` 的 `duration_ms` 分別計算取連線與開始交易，`database.admin_lock` 的 `lock_wait_ms` 包含鎖定查詢往返 |
| 寫入錯誤 | `database.write_step` 的 `phase` 與 `error_code` 協助區分故障位置。重試次數與提交結果以該用例的交易事件為準 |

背景工作每輪間隔 60 秒，最多清理四批，每批 500 筆，整輪共用 5 秒預算。依 `session_cleanup` 的 `run_id` 查詢已確認移除的 `removed`、完成的 `batches` 與總耗時。若 `backlog=present`，觀察 `oldest_expired_age_secs` 是否持續增加。鎖定中的過期列會跳過並保留到後續輪次。Session 驗證不依賴背景清理。

伺服器和管理命令以背景執行緒寫入 stdout，佇列可容納 1,024 筆。佇列已滿或寫入失敗時會捨棄事件，恢復輸出後以 `operation=log_output`、`dropped_events` 回報遺失筆數。程序關閉時最多等待 250 毫秒排空日誌。**管理稽核紀錄也可能遺失**，尤其在持續阻塞直到關閉時，連遺失筆數都可能無法輸出。部署時請監控輸出管道與遺失計數，限制日誌存取與保留期限。若需逐筆保證稽核可追溯，單靠 stdout 無法滿足此要求。

## 執行測試

從專案根目錄執行下列指令。

```bash
docker compose --profile test run --rm --build tests
docker compose --profile test stop test-db
```

`tests` 透過 `TEST_DATABASE_URL` 連線到獨立的 PostgreSQL 資料庫 `latch_test`，並執行 `cargo test --locked --all-targets`。測試庫使用獨立網路與記憶體儲存，停止 `test-db` 後資料即清除。若自行提供測試叢集，測試帳號需要 `CREATEDB`，以便建立獨立的隨機空庫。請勿使用開發庫或正式庫。

## 在主機上執行 Cargo

需安裝 Rust 1.94 或更新版本。在 NixOS 上，從專案根目錄執行 `nix develop .#backend`。預設的 `nix develop` 也會載入同一套開發工具。進入開發環境後，從根目錄開始準備環境變數和資料庫。

```bash
test -f backend/.env || cp backend/.env.example backend/.env
set -a
. ./backend/.env
set +a
docker compose --profile test up -d --wait db test-db
cd backend
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets
cargo run --locked --bin server
```

範例中的連線字串供主機上的 Cargo 使用。主機上的測試庫位址為 `127.0.0.1:5433`。若已由 Compose 啟動 `app`，先執行 `docker compose stop app`，即可在主機使用相同的 API 連接埠。範例密碼僅供本機開發。

## 初始化資料庫

`APP_ENV=development` 時，啟動會先套用內嵌的 SQLx migration，再由 `tower-sessions-sqlx-store` 初始化 Session 表。首次執行建立 User、Admin 與八個權限，重啟保留既有資料。若使用自行管理的 PostgreSQL，先用 `createdb latch` 建立專用開發庫，並依本機帳號調整 `DATABASE_URL`。

部署時由具備建表權限的帳號設定 `DATABASE_URL`，在 `backend/` 執行下列命令。命令完成後即退出。

```bash
cargo run --locked --bin server -- --migrate
```

此次升級也要執行上述命令。它在 Session 表建立後補上 `tower_sessions.latch_session_expiry_idx`，供過期清理使用。已有大量 Session 時，請在維護時段執行，或先由資料表擁有者在交易外執行 `CREATE INDEX CONCURRENTLY IF NOT EXISTS latch_session_expiry_idx ON tower_sessions.session (expiry_date)`，避免長時間阻擋 Session 寫入。

若需要單獨操作業務 migration，可安裝相同版本的 SQLx CLI，在 `backend/` 執行下列指令。這只處理業務表，仍須執行上述初始化命令建立 Session 表。

```bash
cargo install sqlx-cli --version 0.8.6 --locked --no-default-features --features postgres,rustls
cargo sqlx migrate run
```

正式 API 設定 `APP_ENV=production`、`COOKIE_SECURE=true` 與完整的 HTTPS `APP_ORIGIN`（例如 `https://app.example.com`），改用受限的執行帳號連線。啟動只檢查 schema，該帳號需能讀取 `_sqlx_migrations`、業務表與 Session 表，並有相應 schema 的 `USAGE`。勿授予建表或修改權限目錄的權限。

註冊另外需要在 `users` 與 `user_roles` 上的 `INSERT` 權限。帳號及預設角色在同一筆交易中寫入，任一步驟失敗都不會留下未指派角色的帳號。

登入、續期、撤銷與過期清理需要 `tower_sessions.session` 上的 `INSERT`、`UPDATE`、`DELETE`。改密碼需要 `users` 上的 `UPDATE (password_hash, auth_version, updated_at)`。

管理 API 另需 `users` 的 `UPDATE (is_active)`、`roles` 的 `INSERT`、`DELETE` 和 `UPDATE (name, description, updated_at)`、`user_roles` 的 `DELETE`，以及 `role_permissions` 的 `INSERT` 和 `DELETE`。`permissions` 維持唯讀。

## 第一位管理員

先註冊普通帳號，核對本人註冊回應的 `id`。系統尚未驗證信箱所有權，請勿只憑信箱決定提升對象。確認本機 `DATABASE_URL` 指向已初始化的目標資料庫，且連線帳號可以鎖定角色與使用者並寫入 `user_roles`，再於 `backend/` 執行下列指令。

```bash
read -r -p '已核對的使用者 UUID：' user_id
cargo run --locked --bin bootstrap-admin -- "$user_id"
```

命令只接受已存在且啟用的帳號。重複指定同一位啟用中的 Admin 會成功。已有其他啟用中的 Admin 時，命令會拒絕再提升一般帳號。若無法確認提交結果，先查詢目前的角色，再決定是否重送。

### 驗證讀取權限

用上方登入範例取得 Cookie，在登出前執行下列指令。可以沿用提升前的有效 Session。一般 User 預設收到 403，提升後下次請求就會收到 200。未登入時收到 401。

```bash
curl -i -b "$jar" "$base/users/$user_id"       # users.read，含 role_ids
curl -i -b "$jar" "$base/roles?page=1&per_page=20"  # roles.read
curl -i -b "$jar" "$base/permissions"         # permissions.read
```

將角色列表中的 UUID 代入 `GET /roles/{id}` 可取得 `permission_ids`。`GET /users` 與 `GET /roles` 依建立時間、UUID 升序分頁，每頁預設 20 筆，最多 100 筆。

### 授予與撤回讀取權限

在全新開發庫沿用 Bash 範例的 `base`、`headers` 和管理員的有效 Cookie 檔 `jar`。下列指令需要 jq，會另外註冊一個測試帳號。請在管理員登出前執行。

```bash
reader_jar=$(mktemp)
reader='{"email":"second@example.test","password":"second-local-example-1234"}'
reader_id=$(curl -fsS "${headers[@]}" -d "$reader" "$base/auth/register" | jq -er .id)
curl -fsS "${headers[@]}" -c "$reader_jar" -d "$reader" "$base/auth/login"
admin=(curl -fsS -b "$jar" "${headers[@]}")
role_id=$("${admin[@]}" -d '{"name":"Reader"}' "$base/roles" | jq -er .id)
grant_id=$(curl -fsS -b "$jar" "$base/permissions" | jq -er '.[] | select(.name=="users.read") | .id')
curl -i -b "$reader_jar" "$base/users"   # 403
"${admin[@]}" -X PUT "$base/roles/$role_id/permissions" -d "$(jq -nc --arg id "$grant_id" '{permission_ids:[$id]}')"
"${admin[@]}" -X PUT "$base/users/$reader_id/roles" -d "$(jq -nc --arg id "$role_id" '{role_ids:[$id]}')"
curl -i -b "$reader_jar" "$base/users"   # 200
"${admin[@]}" -X PUT "$base/roles/$role_id/permissions" -d '{"permission_ids":[]}'
curl -i -b "$reader_jar" "$base/users"   # 403
curl -i -b "$reader_jar" "$base/auth/me" # 200
curl -fsS "${headers[@]}" -b "$reader_jar" -X POST "$base/auth/logout"
rm -f "$reader_jar"
```

兩種 PUT 都會完整替換集合，使用者永遠保留 User。清空角色權限會影響該角色的所有成員。其他角色仍可授予相同權限。自訂角色只能取得 `users.read`、`roles.read` 和 `permissions.read`。刪除角色前需先解除所有指派。

用 `PATCH /users/{id}` 傳入 `{"is_active":false}` 會撤銷該帳號所有裝置的登入。改回 true 後仍須重新登入。管理員不能停用自己或替換自己的角色。若寫入結果不明，先查詢目前狀態再決定是否重送。

# Latch 開發交接

規格與驗收依 [docs/backend/spec.md](spec.md)。本文件記錄實際進度，接手時先核對「下一步」及「驗證結果」。

## 已完成

- 目錄拆分後，從根目錄執行 Compose、`nix develop .#backend` 與 Python 契約檢查。Cargo 指令在 `backend/` 執行。預設 `nix develop` 也提供相同工具。

- 階段 6 已提供 [OpenAPI 3.1 快照](../../contracts/openapi.json)、離線匯出、開發環境 Swagger UI 及 CI 契約比對。操作方式見 [README](../../README.md#openapi-與-swagger-ui)。

- 總審查修正涵蓋可信代理與限流、空內容契約、背景日誌、Session 過期索引與分批清理、交易及 Session 計時。角色替換在進入 port 前正規化，管理操作共用權限對照，登入與改密碼可注入失敗的密碼工作。部署設定見 [README](../../README.md#反向代理與登入限流)。

- 拆分 [app 組裝入口](../../backend/src/app.rs)，保留 `serve`、`router`、`migrate`、`bootstrap_admin` 與公開錯誤型別。各檔責任見[規格第 2 節](spec.md#2-程式邊界)。

- 總審查 P1-02、P2-02 已補上十個業務讀取的分段計時與錯誤分類，以及密碼工作並行量。排查方式見 [README](../../README.md#用請求識別碼排查延遲)。

- 階段 5 已實作六個管理寫入端點。包含角色建立、修改、刪除、權限完整替換、使用者角色完整替換及帳號啟停。操作範例見 [README](../../README.md#授予與撤回讀取權限)。

- 階段 4 已提供本機 `bootstrap-admin`、使用者詳情、角色列表與詳情及權限目錄。五個受保護讀取端點沿用同一份有效 Session 即時判斷授權。操作步驟見 [README](../../README.md#第一位管理員)。

- 階段 3 已整合登入、登出、Me、改密碼、Session 續期與清理、Origin 與 CSRF 防護、限流及 no-store。GET /users 已按 users.read 即時檢查權限，並回傳分頁的公開欄位。

- 已補齊公開與私有項目的英文 rustdoc。[README 閱讀指南](../../README.md#閱讀英文-rustdoc)從註冊範例說明如何追蹤 Model、trait、實作和錯誤轉換。

- 註冊流程已按職責拆分 `auth/model.rs`、`dto.rs`、`error.rs` 與 `policy.rs`，User 移至 `users/model.rs`。開發指引已將架構審查納入每次 review。

- 建立分階段開發、審查、測試、提交與交接規則。
- 追蹤技能來源及版本鎖定檔 `skills-lock.json`，提供新工作目錄的安裝方式。
- 建立單一 `latch` package、`server`、設定驗證、PgPool、HTTP 錯誤、請求追蹤與限時關閉。完成五張業務表、固定種子、Session schema 初始化與唯讀檢查。
- 完成 `POST /auth/register`。只接受 email、password，檢查 Origin、CSRF 與 JSON，正規化 ASCII Email，保留密碼空白，使用 Argon2id。帳號及預設 User 角色原子寫入。成功回 201，重複信箱回 409，不建立 Session。

## 待辦

- [ ] 在正式代理核對實際直接連線位址和 X-Real-IP 覆寫設定，升級前用 `server --migrate` 建立過期索引。大表先評估建索引的鎖定影響。

- [ ] 上線前以實際部署硬體、代理及代表性資料量驗證容量與限流。確認稽核日誌的存取權和保留期限。

## 決策

- 階段 6 採 `utoipa` 與 `utoipa-swagger-ui`。在 HTTP 層描述 DTO 和操作，組裝層依環境掛載文件。線上 JSON 與版控快照共用產生器，禁止手改快照。沿用既有 Session、CSRF 與 RBAC，無需調整資料庫。

- 代理清單預設為空，使用明確列入的直接來源 IP 及單一 X-Real-IP。超過個別額度回 429，新鍵無可用容量回 503。登出與角色刪除共用空內容檢查。
- stdout 由獨立執行緒消費有界佇列，滿載或輸出失敗時可能遺失事件，含管理稽核。監控 `dropped_events`，程序退出最多等待日誌 250 ms。若要求完整稽核，另行設計持久化方案。

- 新業務路由加入 `app/router.rs` 的 `business` 群組，在套用中介層前完成合併及 405 設定。快取策略由群組指定，追蹤層在逾時轉成回應後寫入標頭，無須另列路徑。共用期限放在 `request.rs`。

- 在 SQLx 讀取回傳業務錯誤前，以固定分類記錄失敗。保留原始錯誤給呼叫端轉換，不將驅動程式訊息寫入日誌。分頁以整筆唯讀交易計時。SQLSTATE 57014 使用 `query_canceled`，涵蓋逾時和外部取消。若外層直接取消 future，未完成的讀取不會產生結束事件。

- 六個管理寫入端點在路由先驗權，交易內共用 READ COMMITTED 和內建 Admin 列鎖，每次重試都重新確認帳號啟用、Admin 身分及對應權限。這會讓不同目標的管理寫入互相等待，壓測時需觀察鎖等待。
- 拒絕停用自己及變更自己的角色，回 409。相同狀態與完全相同的角色集合視為無變更，成功且不寫入。權限替換時只允許三個讀取權限。只有變更提交後才寫稽核紀錄。

- 管理員初始化明確使用 READ COMMITTED。先鎖固定 Admin 角色列，再用下一條 SQL 取得鎖後的最新資料。角色指派不遞增 auth_version。階段 5 的指派及啟停必須沿用相同鎖序。
- 由 database::write 共用註冊、改密碼與初始化的提交分類及有限重試。政策拒絕和已是 Admin 均回滾，只有新指派提交後才寫入提升紀錄。CLI 以 local_operator 表示本機維運者，實際執行人需由主機稽核紀錄識別。

- 使用 tower-sessions-core 0.15 的 Record、Id、SessionStore 及既有 PostgreSQL store。登入建立全新記錄，續期只 UPDATE 仍有效的列，避免 save 的 upsert 在登出後重建 Session。以 expiry_date 欄位判定閒置期限，每次另檢查 issued_at。每輪最多四批各 500 筆，共用 5 秒預算，驗證不依賴排程。
- 註冊與登入共用程序內的來源 IP 額度。每種限流鍵最多保留 4096 個。正式服務遵守 COOKIE_SECURE，直接使用 app::router 的測試預設 Secure。

- Rustdoc 使用英文，專案指引與交接維持繁體中文。新增或修改程式時同步維護說明，依[第 7 節](spec.md#設定與品質檢查)檢查私有項目、文件連結和範例。階段 3 起沿用這些檢查。

- 業務型別依功能獨立放在 model.rs，業務錯誤集中於各模組的 error.rs，共用 HTTP 錯誤格式留在 src/error.rs。依[架構審查清單](spec.md#每次變更的架構審查)檢查實際的依賴與失敗路徑，按需建檔。

- 階段 2 設定 `HASH_CONCURRENCY` 預設 2，允許 1–32。blocking 工作持有許可直到運算結束，容量用完回 503。註冊 body 上限 16 KiB。交易共用 HTTP 截止時間並預留 100 ms 回應，已回滾的 40001、40P01 最多重試兩次，提交結果不明記錄 outcome_unknown 並拒絕重播。

- 階段 1 以 SQLx 0.8.6 內嵌業務 migration，Session 表由 tower-sessions-sqlx-store 0.15.1 初始化。開發啟動自動處理兩者，正式部署先以 migration 帳號執行 `server --migrate`，API 帳號只檢查 schema。管理員提升留到階段 4。

- 全新專案直接使用 `users.auth_version`，按規格分配資料擁有權。應用服務依賴窄 port 與純 Rust 規則，PostgreSQL adapter 負責交易與鎖定，Axum 邊界負責 HTTP 與身分整合，`app` 負責組裝。
- 技能內容以鎖定的上游版本安裝到被忽略的本機目錄。版控只保留技能來源及版本，不包含上游工作流程或測試資料。

## 工作紀錄

- 2026-12-29　開始核對目錄拆分後的建置與驗收。Compose 使用根目錄的建置內容，Cargo 在 `backend/` 執行，測試映像維持相同的後端與共用契約相對位置。
- 2026-12-29　為前端整合將共用 OpenAPI 快照移至 `contracts/openapi.json`，保留開發環境的 `/api-docs/openapi.json` 網址。

- 2026-12-29　階段 6 產生器與路由已整合。初次驗證發現 untagged enum 未繼承拒絕未知欄位的設定、角色 PATCH 的最少欄位數被產生成上限，以及分頁參數誤標必填。以 `strict_object` 和明確的分頁參數註解修正，加入正反例檢查。序列化前排序鍵值以固定擴充欄位的順序。
- 2026-12-29　**架構審查**　依規格第 2、5、6、7 節從 `app::serve`、匯出範例及 HTTP 路由追至 DTO、錯誤與回應。
  - **單一職責**　`src/app/openapi.rs:39` 組裝契約，`src/app/swagger.rs:24` 提供 UI 與 JSON，匯出範例只寫標準輸出。
  - **累積複雜度**　操作宣告按功能分組。組裝層集中處理存取政策、共用回應與嚴格物件，避免每個 Handler 重複設定。
  - **依賴方向**　ToSchema 限於 HTTP 表示型別。純規則、用例與 PostgreSQL adapter 不依賴 OpenAPI。
  - **重複知識**　沿用 Cookie 名稱、管理權限對照與 `src/error.rs:107` 的回應映射。方法與路徑仍分別宣告於 Axum 和契約，透過規格表比對和 HTTP 測試防止偏離。
  - **變更成本**　線上與離線共用排序輸出。升級衍生巨集時需核對 `src/app/openapi/requests.rs:17` 的單一變體假設。整合測試 `tests/openapi.rs:54` 從啟動日誌讀取動態連接埠，變更日誌格式時需同步核對。
  - **全局架構**　`src/app/router.rs:63` 僅在開發環境合併文件路由，未改變身分、授權、資料擁有權、交易責任與錯誤語意。正式模式及預設模式均已驗證文件不可存取。
- 2026-12-29　`nix develop --offline -c cargo build --lib` 完成依賴建置，鎖定 utoipa 5.5.0 與 utoipa-swagger-ui 9.0.2（vendored）。已啟動專用 PostgreSQL 17，整合測試控制庫為 latch_test，瀏覽器驗收另用 latch_browser_test。
- 2026-12-29　階段 6 實作開工。先核對工具鏈與依賴，再整合 DTO、契約、文件路由、CI 及瀏覽器驗收。

- 2026-12-29　階段 6 需求定義開工。核對規格、交接、Cargo.toml、兩份 migration、路由及環境設定。此輪只更新文件，保留既有 Nix 與審查檔案變更。

- 2026-12-29　**架構審查**　依規格第 2、5、6、7 節複核本次修正。
  - **單一職責**　`src/bin/support/mod.rs` 負責有界輸出，`src/app/maintenance.rs:41` 管理清理預算，`src/auth/session.rs:178` 保留 Session SQL。兩個命令在 Tokio 結束後限時排空，管理命令成功訊息有保留位置。
  - **累積複雜度**　`src/roles/model.rs:102` 的 ManagementDecision 區分變更、無變更及拒絕。`src/roles/management.rs:71` 只提交變更，其餘回滾。已確認回滾的可重試錯誤仍重跑完整驗權。
  - **依賴方向**　`src/auth/service.rs:38` 依賴 HashPassword 與 VerifyPassword 等窄介面，具體工作由組裝層提供。users 經 roles 的顯式匯出取用管理交易與純規則。業務服務未依賴 HTTP、Session 或 SQLx。
  - **重複知識**　`src/request.rs:52` 統一登出與 DELETE 空內容契約。`src/roles/model.rs:60` 集中權限與操作名稱，路由及交易仍分別驗權。
  - **變更成本**　新增管理動作時，在 ManagementOperation 定義權限與名稱，由 `src/app/router.rs:55` 和對應 adapter 指定動作，補上端點及交易測試。調整現有動作的權限只需修改共用對照和預期測試。
  - **全局架構**　HTTP → `src/roles/assignment_service.rs:26` → PgUserRoles，進入 port 前正規化，鎖後驗證集合與 Admin 保護。users 寫帳號，roles 寫關聯，permissions 仍唯讀。認證流程經 PgAuth 及 Session 介面，儲存失敗拒絕操作。寫入逾時補上 deadline_exceeded，外層取消仍可能缺少未完成步驟的計時。
- 2026-12-29　複核修正完成。初始化會檢查過期索引有效性和第一個鍵，既有無索引資料庫仍可唯讀驗證。保留原兩份業務 migration。日誌佇列滿載、輸出失敗及程式退出均有遺失風險，已在 README 說明。

- 2026-12-29　初次整合時清理函式與呼叫端尚未同步，更新後編譯通過。代理測試單獨掛載 auth 路由時遺漏 RequestDeadline，補齊後兩條 500 回應均恢復預期 422。首次冒煙驗收的自動審批因用量限制中斷，續做後獲准。修正臨時腳本的 Python 模組別名後，實際代理與 stdout 阻塞驗收通過。複核另發現管理員命令成功訊息同步寫入 stdout，接續改由有界佇列處理。

- 2026-12-29　開始總審查後的修正。按規格第 2、5、6、7 節分工處理 HTTP 與日誌、核心依賴及 Session 維運。保留既有 Nix 暫存變更與未追蹤的舊審查報告。沙箱無法寫入 Nix 快取，改用 Nix store 的 Rust 1.100.1 和 PostgreSQL 17.12。基線 `cargo check --locked` 通過。以 `initdb -D "$D/data" --auth=trust --locale=C --encoding=UTF8` 初始化本次臨時叢集，核准後以 `pg_ctl -D "$D/data" -l "$D/server.log" -o "-k $D -h 127.0.0.1 -p 58746" start` 和 `createdb latch_test` 建立隔離控制庫。

- 2026-12-29　**架構審查**　已將六項必查問題寫入 [AGENTS.md](../../backend/AGENTS.md#模組設計與架構審查) 和[規格第 7 節](spec.md#每次變更的架構審查)。以 HTTP 反向依賴 app 及快取路徑重複維護為例，要求後續審查逐項提供依據。僅變更文件，未改動執行流程或資料邊界。`git diff --check` 通過，另用 `sed` 和 `grep -Fq` 確認兩份文件的六項名稱、原四項檢查及章節連結。

- 2026-12-29　開始將 app 拆分時發現的審查缺口納入開發指引與規格第 7 節，涵蓋組裝層及本次差異以外的相關程式碼。

- 2026-12-29　**架構審查通過**。依規格第 2、5、6、7 節對照拆分前後的 `serve`、`build_router`、`trace_request` 和 `serve_with_pool`。16 個業務端點沿用原 adapter 和驗權順序，auth、users、roles 的 Handler 改從 request 取得期限。資料擁有權、交易、錯誤映射及關閉順序維持不變。已移除重複的快取路徑清單，未發現阻礙交付的問題。

- 2026-12-29　透過 `nix develop --offline` 使用 Cargo 與 PostgreSQL 17.12。拆分前以 `TEST_DATABASE_URL=postgres://mingbara@127.0.0.1:58639/latch_test cargo test --locked --offline --test readiness` 確認新增的快取斷言與原有行為一致，3 項通過。
- 2026-12-29　開始拆分 app 組裝層，保留公開入口、授權順序與關閉流程，補測快取規則。

- 2026-12-29　**架構審查通過**。依規格第 2、5.2、7 節追蹤 `trace_request`、`CurrentUser`、`authorize`、`PgPermissions` 及各業務讀取。共用 `observe_read` 僅在資料庫層取得單一連線，users、roles 各自維持 REPEATABLE READ 唯讀交易。原有欄位、寫入責任、重試及 HTTP 錯誤映射不變。`PasswordHasher::run` 由 blocking 工作持有許可，取消請求後仍受上限約束。密碼日誌以實際 server 核對，整合測試的局部 subscriber 僅涵蓋請求任務。

- 2026-12-29　完成十個業務讀取操作與密碼工作觀測。以 `cargo build --locked --bins` 及獨立 latch_smoke_test 啟動 `RUST_LOG=trace HASH_CONCURRENCY=1 target/debug/server`。註冊 201、登入 200、讀取使用者 403，經 `target/debug/bootstrap-admin <uuid>` 提升後五個受保護讀取皆 200。用回應識別碼查到授權、讀取及密碼工作欄位，未見測試信箱、密碼、Session ID、PHC、SQL 或連線字串。`cargo test --locked --test read_tracing` 兩項通過，移除未使用的匯入。

- 2026-12-29　依 12 月 28 日總審查的驗收順序啟動 P1-02、P2-02。核對 Cargo.toml 和兩份 migration，維持既有 schema、交易與對外錯誤契約。以 `nix develop --offline` 在 127.0.0.1:58629 啟動獨立 PostgreSQL，控制庫為 latch_test。

- 2026-12-28　**架構審查**。依規格第 2、4、5、6、7 節，從 app::build_router 的 CurrentUser、authorize 及 request::check_management_headers 追到 RoleManagement、UserRoleStore、UserStatusStore。核心簽名不含 Axum、Session 或 SQLx。由 management::run 在單一交易重新驗權，roles 寫角色和兩張關聯表，users 寫啟停和 auth_version。bootstrap 共用 lock_admin、lock_activity 和 admin_facts。核對 role DTO 的省略與 null、公開欄位、唯一值與外鍵衝突、提交不明及拒絕路徑。初審補齊 DELETE 非空輸入拒絕、權限差異稽核與 updated_at，帳號更新改採 statement_timestamp()，避免長時間等鎖後寫回交易開始時間。修正 HeaderMap 匯入和並行測試暫時值的生命週期。

- 2026-12-28　以 `initdb -D "$D/data" -A trust --locale=C -E UTF8` 建立獨立 PostgreSQL 17.12，僅監聽 127.0.0.1:58595。分開建立 latch_test 與 latch_smoke_test。後者以 `target/debug/server --migrate` 完成初始化，另授予 latch_api 必要的資料讀寫權，permissions 僅允許讀取。

- 2026-12-28　階段 5 開工。核對 Cargo.toml 和兩份 migration，沿用現有唯一索引、外鍵和 auth_version。roles 管理角色及關聯，users 管理帳號狀態。所有管理寫入共用 Admin 列鎖，在鎖後重新查驗身分和權限。保留已暫存的 flake.lock、flake.nix。

- 2026-12-28　**架構審查**。依規格第 2、4、5、6、7 節追蹤 bootstrap-admin → app::bootstrap_admin → BootstrapStore → PgBootstrap::promote_once。roles 持有 user_roles 寫入，鎖後由 policy::bootstrap 判斷，確認提交不明不重播。初審修正分頁 port 依賴 HTTP、交易重試抽取時誤改 Me 欄位、政策拒絕被記為成功及測試連線隔離問題。由 build_router 注入查詢實作，CurrentUser → authorize → EffectivePermissions 先授權再查目標。核對 DTO 公開欄位、404、503 映射與 no-store，users、roles、permissions 無 Session 套件依賴。

- 2026-12-28　以 `nix develop --offline` 取得工具，`cargo test --offline --locked --no-run` 通過原有程式編譯。啟動獨立 PostgreSQL 17.12，控制庫 latch_test 和冒煙庫 latch_smoke_test 分開。

- 2026-12-28　階段 4 開工。沿用現有 auth_version 和兩份 migration，由 roles 負責初始化與角色讀取，users 提供詳情，permissions 提供目錄及即時授權。保留已暫存的 Nix 檔案。

- 2026-12-28　**架構審查**。依規格第 2、5、7 節追蹤 auth::http → service → PgRegistration，確認雜湊與驗證在交易外共用許可，users::replace_password 以版本條件更新並遞增版本。修正改密碼未共用已回滾交易重試的問題，現在由 finish_write 和 retry_write 共用截止時間及提交分類。提交後以 75 ms 限時清除當前 Session，失敗仍由版本撤銷。共用 UserResponse 移至 users::dto，避免 users 依賴 auth 的 HTTP 型別。確認 CurrentUser 只公開 ID，authorize 即時查權限，業務模組不讀 Cookie。未驗證五倍負載或多程序限流。
- 2026-12-28　指定的 Sol 實作代理因用量上限中止，主代理接手完成 HTTP、查詢與測試整合。測試庫和冒煙庫分離，未調整既有 migration。已暫存的 flake.nix 和 flake.lock 保持原狀。

- 2026-12-28　階段 3 開工。確認既有 auth_version 可直接使用。為完成第 7 節冒煙測試，提前實作 GET /users 及 users.read 即時檢查，其他讀取 API 和管理員初始化仍排在階段 4。Nix 沙箱無法寫入快取，改在允許的環境執行 nix develop。PostgreSQL 17 只在本機 58583 埠提供本次隔離驗收。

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

推送後確認 GitHub Actions 在 `backend/` 執行 Rust 檢查，並從根目錄執行 `python scripts/check_openapi.py`。

修改 HTTP 契約時，先更新[規格表](spec.md#6-http-契約)與 DTO、操作宣告及測試，依 README 重新匯出，審查快照差異後一起提交。升級 utoipa 時重查嚴格物件及 PATCH 欄位限制。

既有上線前驗證仍需執行。

1. 依 README 在正式 HTTPS 代理上重做本機已通過的來源隔離、非可信連線偽造轉送標頭、429 與 Retry-After 檢查，確認 stdout 收集器可跟上流量。
2. 在部署環境用 release 版本及實際 HTTPS 代理重測登入、讀取、管理混合負載。以固定到達率比較基準與五倍流量，收集 CPU、記憶體、雜湊名額、連線池和 Admin 鎖等待。依實測調整 HASH_CONCURRENCY 與限流，保留 Argon2id 強度。

## 驗證結果

### 2026-12-29 目錄拆分

- `docker compose --profile test config --quiet`、`nix develop .#backend` 內的 `cargo metadata --locked --offline --no-deps --format-version 1`、`git check-ignore` 環境檔與建置產物檢查通過。相對文件連結均可解析。
- 在 `backend/` 執行 `cargo fmt --all -- --check`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo clippy --locked --lib --bins -- -D clippy::missing_docs_in_private_items`、`cargo test --locked --doc`（1 項）及 `RUSTDOCFLAGS="-D warnings -D missing_docs" cargo doc --locked --no-deps --document-private-items` 通過。
- `cargo run --locked --offline --example export_openapi | cmp - ../contracts/openapi.json` 逐位元組一致。根目錄的 `python scripts/check_openapi.py` 搭配 openapi-spec-validator 0.7.2 通過 17 個操作。
- `TEST_DATABASE_URL=postgres://mingbara@127.0.0.1:58691/latch_test cargo test --locked --all-targets` 在專用 PostgreSQL 17 通過 91 項，驗收後已停止臨時叢集。
- `docker compose -p latch-layout-check --profile test build app tests` 成功。主機 5433 已占用，僅驗收時以 `ports: !reset []` 取消 test-db 對外映射，執行 `docker compose -f compose.yaml -f - -p latch-layout-check --profile test run --rm -T tests cargo test --locked --offline --test openapi` 通過 2 項，已用 `docker compose -p latch-layout-check --profile test down` 清理。

#### 架構審查

- **單一職責與累積複雜度**　Compose 選擇建置目標，`backend/Dockerfile` 保留原有分階段建置。CI 設定 Cargo 預設目錄，只有 Python 步驟切回根目錄，無須在各指令重複切換。
- **依賴方向與重複知識**　`backend/examples/export_openapi.rs` 與 `backend/src/app/swagger.rs` 共用 `app::openapi_json`。修正拆分後 `backend/tests/openapi.rs:269` 找不到快照及 `scripts/check_openapi.py:143` 找不到規格表的問題。測試與 CI 讀取同一份快照，服務執行時不依賴儲存庫檔案。
- **變更成本與全局架構**　新增端點沿用既有匯出和 HTTP 比對。若新增建置輸入目錄，需同步更新 Dockerfile 和根目錄的 `.dockerignore`。測試資料庫仍獨立，序列化錯誤仍由 CLI 回傳或由 HTTP 映射為內部錯誤。資料擁有權、交易、前端契約與權限均未變更。

### 先前驗證紀錄

- 2026-12-29　共用快照搬遷後，`cargo fmt --all -- --check`、`cargo run --locked --offline --example export_openapi | cmp - contracts/openapi.json`、`python3 scripts/check_openapi.py`（17 個操作）、專用 PostgreSQL 的 `cargo test --locked --offline --test openapi`（2 項）與 `git diff --check` 通過。架構審查確認 CI、Docker 測試映像與整合測試共用相同檔案，HTTP 路由和資料庫邊界保持不變。
- 2026-12-29　`docker build --target tests .` 以 Rust 1.94 完成所有測試目標的編譯與映像建置。測試執行使用本機 Nix 工具鏈。已停止臨時伺服器，`pg_ctl -D /tmp/latch-six.ZzTdk6Zs/pg stop -m fast` 成功關閉專用叢集。
- 2026-12-29　階段 6 本機驗收通過。Nix 開發環境執行 `cargo fmt --all -- --check`、`cargo clippy --locked --all-targets --all-features -- -D warnings`、`cargo clippy --locked --lib --bins -- -D clippy::missing_docs_in_private_items`、`TEST_DATABASE_URL=postgres://mingbara@127.0.0.1:58471/latch_test cargo test --locked --all-targets`（91 項）、`cargo test --locked --doc`（1 項）及 `RUSTDOCFLAGS="-D warnings -D missing_docs" cargo doc --locked --no-deps --document-private-items` 均通過。已新增 GitHub Actions 工作流程，遠端執行結果待推送後確認。

- 2026-12-29　兩次 `cargo run --locked --offline --example export_openapi` 逐位元組比對相同，`python3 scripts/check_openapi.py` 驗證 OpenAPI 3.1.0 及 17 個操作通過。開發服務回傳的 JSON 亦與快照一致。
- 2026-12-29　以 Playwright 驅動本機 Chrome 159，使用專用 latch_browser_test 及 `http://127.0.0.1:58472/swagger-ui/`。Try it out 註冊 201、登入 200、Me 200。同源 fetch 省略 CSRF 登出回 403，UI 登出 204，再查 Me 回 401。瀏覽器自行處理 Cookie，未觀察到外部請求。
- 2026-12-29　階段 6 文件檢查。執行 `git diff --check` 與 Python 靜態比對，8 個新增相對連結及錨點有效，第 6 節原有 16 列操作與 HEAD 相同。僅修改 Markdown，未執行 Cargo、資料庫或瀏覽器測試。
- **架構審查**　依規格第 2、5、6 節核對 `src/app/router.rs`、`src/app/health.rs`、`src/auth/http.rs`、`src/auth/session.rs`、`src/config.rs` 及 `src/request.rs`。文件產生與路由掛載分工，集中組裝以限制複雜度，依賴留在 HTTP 層。共用產生器減少重複定義與同步成本，整體沿用授權、交易及錯誤邊界。實作後仍須驗證快照與實際路由一致，以及正式環境不暴露文件。

- 2026-12-29　總審查修正後，`TEST_DATABASE_URL=postgres://mingbara@127.0.0.1:58746/latch_test cargo test --locked --all-targets` 89 項通過，含 lib 44 項、兩個執行檔各 2 項、tests 目錄 41 項。lib 含使用真實 PostgreSQL 的清理測試，驗證 2,001 筆過期資料、鎖定列、四批上限和保留有效資料。整合測試涵蓋同名錯誤索引、Admin 鎖逾時 503 與解除後 201、請求識別碼、Session 失敗分類、空內容及 CLI 輸出。
- `cargo fmt --all -- --check`、`cargo build --locked --bins`、`cargo clippy --locked --all-targets --all-features -- -D warnings`、`cargo clippy --locked --lib --bins -- -D clippy::missing_docs_in_private_items`、`cargo test --locked --doc`（1 例）、`RUSTDOCFLAGS="-D warnings -D missing_docs" cargo doc --locked --no-deps --document-private-items` 和 `git diff --check` 通過。
- 在獨立 latch_smoke2_test 執行兩次 `target/debug/server --migrate`。以 `APP_ENV=production TRUSTED_PROXY_IPS=127.0.0.1 BIND_ADDR=127.0.0.1:58747` 啟動伺服器，由臨時 Python HTTP 代理在 58748 覆寫 X-Real-IP。代理與直接連線各測 31 次，個別來源第 31 次回 429 並帶 Retry-After，另一來源能註冊登入。驗證管理員提升、非空登出與 DELETE 回 422 且無副作用、空內容成功、舊 Cookie 回 401、日誌未見測試密碼與 Session ID。stdout 滿管道下 bootstrap-admin 正常退出。暫停讀取伺服器 stdout 期間 1,200 次 /ready 皆 200，SIGTERM 正常退出。已用 `pg_ctl -D /tmp/latch-review.MdOf47fc/data stop -m fast` 關閉測試叢集。未驗證部署 TLS、正式代理、Docker 建置或五倍負載。

- 2026-12-29　app 拆分後，`TEST_DATABASE_URL=postgres://mingbara@127.0.0.1:58639/latch_test cargo test --all-targets --locked --offline` 通過 37 個單元及 40 個整合測試。`cargo fmt --all -- --check`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo clippy --lib --bins -- -D clippy::missing_docs_in_private_items`、`cargo test --doc`（1 例）、`RUSTDOCFLAGS="-D warnings -D missing_docs" cargo doc --no-deps --document-private-items` 全過。
- 在獨立 `latch_smoke_test` 執行 `target/debug/server --migrate`，以 `APP_ENV=production` 啟動 `target/debug/server` 並直連 loopback。`GET /ready` 回 200，未登入的 `GET /users` 回 401。向 `POST /auth/register` 宣告 100 bytes 只送 1 byte，10 秒後回 503 `request_timeout`，401 和 503 都有 no-store 和請求 ID。SIGTERM 正常退出，已用 `pg_ctl -D /tmp/latch-app.8eZm9aMJ/data stop -m fast` 關閉測試叢集。未涵蓋部署代理。

- 2026-12-29　P1-02、P2-02 通過。`TEST_DATABASE_URL=postgres://mingbara@127.0.0.1:58629/latch_test cargo test --all-targets --locked` 通過 37 個單元和 40 個整合測試。連線池耗盡及 statement_timeout 各回 503，日誌分別為 `pool_timeout` 和 `query_canceled`，解除後各回 200。已用 `pg_ctl -D "$D/data" stop -m fast` 關閉臨時 PostgreSQL 17.12。
- `cargo fmt --all -- --check`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo clippy --lib --bins -- -D clippy::missing_docs_in_private_items`、`cargo test --doc`（1 例）、`RUSTDOCFLAGS="-D warnings -D missing_docs" cargo doc --no-deps --document-private-items` 全過。另跑 `cargo clippy --all-targets --all-features -- -W clippy::pedantic`，修正新文件的 SQLx 標記，仍有既有時間轉型及測試長度等提示。未驗證正式代理或五倍流量。

- 2026-12-28　階段 5 功能驗收通過。`cargo fmt --all -- --check`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo clippy --lib --bins -- -D clippy::missing_docs_in_private_items`、`RUSTDOCFLAGS="-D warnings -D missing_docs" cargo doc --no-deps --document-private-items` 全過。`TEST_DATABASE_URL=postgres://mingbara@127.0.0.1:58595/latch_test cargo test --all-targets --locked` 通過 34 個單元和 38 個整合測試。`cargo test --doc` 通過 1 個範例。額外執行 `cargo clippy --all-targets --all-features -- -W clippy::pedantic`，仍有測試長度、雙層 Option 和時間運算等提示。雙層 Option 用來區分 PATCH 省略欄位和明確清空。已用 `pg_ctl -D "$D/data" stop -m fast` 停止臨時叢集。

- 2026-12-28　`cargo test --test management --locked` 8 項通過。涵蓋同一 Session 授撤權、多角色、六端點越權、內建角色、錯誤集合與故障回滾、並行集合替換、兩位 Admin 同時停用對方及注入 40001 後撤權。停用重送只遞增一次版本，保留至重新啟用後才使用的第二份 Cookie 仍回 401。
- `cargo build --bins --locked` 後以 `target/debug/server` 和 `target/debug/bootstrap-admin <uuid>` 實測。開發設定下執行 README 的 Bash 範例，依序取得 403、200、403、200。限權測試首次因臨時腳本變數尚未定義中止，修正後以全新 latch_load_test 重跑。使用 APP_ENV=production、COOKIE_SECURE=true 和 HTTPS Origin，Python HTTPConnection 直接連 loopback，未涵蓋 TLS 終端。六端點逐一缺 Origin 或 CSRF 標頭均回 403。另一交易持有 Admin 鎖時約 1.01 秒回 503，解除後可更新。以 X-Request-ID 查到授權、交易耗時及提交差異，相同 PUT 重送無第二筆變更。未在日誌找到測試信箱、密碼、Cookie、PHC 或連線字串。

### 本機短時併發抽測

2026-12-28，PostgreSQL 17.12、debug 版本、2 帳號、3 角色、8 權限、預設 2 個雜湊名額。Python 同步啟動 1 或 5 個工作執行緒，逐次新開 HTTP 連線。登入每個執行緒僅送一次，讀取與混合每個執行緒各送 40 次。混合負載每五次有一次 PATCH 同一角色描述，其他皆為 GET /users。延遲含錯誤回應，按最近排名取值。

| 情境 | 併發 | 請求數 | 總秒數 | p95 / p99 毫秒 | 錯誤率 |
|---|---:|---:|---:|---:|---:|
| 登入 | 1 | 1 | 0.579 | 572.26 / 572.26 | 0% |
| 登入 | 5 | 5 | 0.408 | 406.79 / 406.79 | 60% |
| 讀取 | 1 | 40 | 0.311 | 8.69 / 10.54 | 0% |
| 讀取 | 5 | 200 | 0.639 | 31.18 / 43.88 | 0% |
| 混合 | 1 | 40 | 0.355 | 13.02 / 14.09 | 0% |
| 混合 | 5 | 200 | 0.750 | 36.47 / 51.38 | 0% |

五個同時登入中三個因雜湊名額用盡在 5 毫秒回 503 capacity_unavailable，後續登入成功。樣本很少，登入分位數只代表樣本最大值。增加併發未固定每秒流量，尚未驗證正式五倍流量容量。

### 先前階段

- 2026-12-28　階段 4 驗收通過。`cargo fmt --all -- --check`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo clippy --lib --bins -- -D clippy::missing_docs_in_private_items` 通過。`TEST_DATABASE_URL=postgres://mingbara@127.0.0.1:58594/latch_test cargo test --all-targets --locked` 通過 54 項，含並行提升、觸發器略過寫入時回滾及 SQLSTATE 40001 後重試。`cargo test --doc` 通過 1 項，`RUSTDOCFLAGS="-D warnings -D missing_docs" cargo doc --no-deps --document-private-items` 通過。額外 `cargo clippy --all-targets --all-features -- -W clippy::pedantic` 仍有傳值、測試長度等提示。臨時 PostgreSQL 已停止。未執行五倍負載驗證。

- 2026-12-28　`cargo test --test rbac --locked` 3 項通過，涵蓋無 Session 表的權限查詢、公開欄位、分頁、授權先於 404、多角色聯集與即時撤權。以 `target/debug/server` 和 `target/debug/bootstrap-admin <uuid>` 在 latch_smoke_test 實測，五個 GET 依序回 401、403、200。重複提升成功，同一 Cookie 取得兩個角色及八個權限，登出 204 後舊 Cookie 讀取角色回 401。抽查日誌未含測試信箱、密碼及連線字串。

- 2026-12-28　階段 3 通過。使用 Nix 工具鏈執行 `cargo fmt --all -- --check`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo clippy --lib --bins -- -D clippy::missing_docs_in_private_items`、`cargo test --doc`（1 個範例）、`RUSTDOCFLAGS="-D warnings -D missing_docs" cargo doc --no-deps --document-private-items` 全過。初次 Clippy 提示測試模組位置和 ok().expect()，已修正。
- `TEST_DATABASE_URL=postgres://mingbara@127.0.0.1:58583/latch_test cargo test --all-targets --locked` 通過 19 個單元及 23 個整合測試。涵蓋 Session 輪換、到期、並行續期與登出、故障恢復、改密碼後跨裝置撤銷、並行更新只成功一次、40001 回滾重試、撤權、分頁及限流。
- `target/debug/server --migrate` 初始化 latch_smoke_test。以受限帳號及 `APP_ENV=production COOKIE_SECURE=true RUST_LOG=trace target/debug/server` 在 loopback 執行 Python HTTPConnection 冒煙測試。註冊、登入、Me、列表、登出、重送舊 Cookie 依序回 201、200、200、403、204、401。改密碼回 204，舊 Cookie 與舊密碼各回 401，新密碼登入回 200。確認 Cookie 屬性與 no-store，日誌沒有測試信箱、密碼、PHC、Cookie 值及連線字串。此次使用 HTTPS Origin 模擬反向代理後端，未驗證 TLS 終端。服務正常退出，已用 pg_ctl stop 關閉隔離叢集。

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

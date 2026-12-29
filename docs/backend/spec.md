# Latch｜Axum 登入與角色權限系統實作規格 v1.3

**實作入口**　新專案使用 Cargo package `latch`，保留 `server` 及 `bootstrap-admin` 兩個執行檔。第 2 節界定依賴方向，第 5 節規範執行行為，第 7 節列出驗收方式。既有 16 個業務 HTTP 契約沿用 v1.1。v1.3 新增 [OpenAPI 3.1 契約](#openapi-31-契約)。

**第一個可驗收成果**　使用者註冊、登入後能取得自己的資料。管理員授予讀取使用者的權限後，該使用者可查詢列表。管理員撤回權限後，同一個瀏覽器下一次請求收到 403。登出後再使用舊 Cookie 會收到 401。

後端原始碼、migration 與測試路徑以 `backend/` 為基準。本文的 Cargo 指令皆從 `backend/` 執行。

## 1. 範圍與預設決策

單一 Rust 專案、單一 Axum JSON API、單一 PostgreSQL。預設瀏覽器與 API 同源，開發時前端可用反向代理。前端畫面不在這次交付範圍。若已有專案，沿用既有 crate 名稱、工具鏈、目錄慣例與 migration 歷史，先確認依賴相容性。

| 用途 | 選擇 |
|---|---|
| HTTP 與執行環境 | Axum、Tokio、Serde、Tracing |
| SQL 與 migration | SQLx、PostgreSQL，使用參數綁定與共用 PgPool |
| 登入 | tower-sessions、tower-sessions-sqlx-store 的 PostgreSQL 後端 |
| 密碼 | RustCrypto argon2，使用 Argon2id |
| 授權 | 多角色權限聯集，預設拒絕，依當前資料庫狀態判定 |

第一版不做 JWT、Redis、OAuth/OIDC、MFA、信箱驗證、忘記密碼、租戶、角色繼承、個人額外權限或泛型 Repository。Email 只作登入識別，尚未證明信箱所有權。

以下為可調整的產品預設。註冊後另行登入，修改密碼後所有裝置重新登入。保留兩個內建角色，管理權限只交給 Admin，一般自訂角色可以自由組合讀取權限。先用單一程序限流。閒置期限 24 小時，絕對期限 7 天。

## 2. 程式邊界

採用 **Modular Monolith（模組化單體）**。按業務能力組織程式碼，在功能內使用 Ports & Adapters 隔離 I/O。第一版維持一個 Cargo package、一個 API 程序、一個 PostgreSQL。管理命令重用相同的應用邏輯。

**判斷分層是否成功的方式**　修改「最後一位管理員不能被停用」時，只需改純 Rust 規則與測試。調整列鎖或索引時，只需改 PostgreSQL 實作與遷移。更換登入憑證時，查詢使用者的業務程式碼不變。

### 功能與資料擁有權

| 模組 | 唯一寫入責任 | 可供其他模組使用的契約 |
|---|---|---|
| users | users，包括密碼雜湊、帳號狀態、auth_version | 建立帳號、查詢公開資料、限定 auth 使用的驗證資料、變更密碼與狀態 |
| auth | Session 儲存、輪換和撤銷 | 註冊與登入流程、身分驗證、密碼雜湊與驗證 |
| roles | roles、user_roles、role_permissions | 指派角色、替換權限、建立與維護角色、管理員保護規則 |
| permissions | permissions 目錄只由版本化 migration 寫入 | 權限代碼、目錄查詢、有效權限判定。允許唯讀 JOIN 角色關聯表 |
| app | 無業務資料 | 組裝 Router、設定、具體 adapter、連線池、背景清理與關閉流程 |

種子資料由 migration 一次建立。管理命令與 HTTP 共用同一套寫入規則。跨模組讀取只公開必要欄位，禁止直接修改其他模組的表、重用其私有 SQLx row 或靠背景工作補齊必要關聯。跨表讀取投影可直接 JOIN，欄位調整時由整合測試檢查受影響的查詢。

### 依賴方向與檔案配置

以下箭頭代表原始碼依賴。執行時由 app 注入具體 adapter。

```mermaid
flowchart TD
    App["app 組裝"] --> Web["Axum 與 CLI"]
    App --> Pg["PostgreSQL 實作"]
    Web --> DTO["HTTP DTO"]
    DTO --> Model["業務型別"]
    Web --> Use["應用服務"]
    Use --> Model
    Model --> Policy["純 Rust 領域規則"]
    Use --> Policy
    Use --> Port["用例需要的儲存契約"]
    Pg --> Port
```

每個功能在自己的目錄內依職責分檔。業務型別即使短小，也放在該功能的 `model.rs`。下表以 roles 為例，auth、users、permissions 採用相同慣例。只在有對應職責時建立檔案，無須預建空模組。

| 位置 | 責任與限制 |
|---|---|
| src/roles/mod.rs | 宣告子模組，僅對外匯出必要的型別、常數與操作，限制可見範圍 |
| src/roles/model.rs | 業務資料、命令、結果與值物件。建構函式可呼叫純規則，確保型別建立時符合必要條件 |
| src/roles/dto.rs | HTTP 請求與回應格式、序列化設定、DTO 與業務型別間的轉換。回應只列出契約允許的欄位 |
| src/roles/error.rs | 模組的驗證錯誤與業務錯誤。以用例需要的語意描述失敗，避免依賴 HTTP 狀態碼或 SQLx 錯誤 |
| src/roles/http.rs | 路由、Handler、HTTP 輸入與標頭檢查、呼叫用例、選擇回應狀態，將業務錯誤轉成共用的 HttpError |
| src/roles/service.rs | Application Service 編排用例，定義需要的窄介面、操作順序與原子性。接受操作者 ID 和命令，回傳業務結果 |
| src/roles/policy.rs | 只依賴型別化資料，決定能否委派、是否保留 Admin。初期用純函式，出現多套可替換規則才採 Strategy |
| src/roles/postgres.rs | PostgreSQL adapter。封裝 SQLx、私有查詢列（Row）、列映射、鎖、交易與資料庫錯誤轉換 |
| src/error.rs | 共用 HttpError，統一 HTTP 狀態碼、穩定錯誤代碼與安全的 JSON 訊息 |
| src/config.rs、src/app.rs | 解析設定、公開啟動與組裝入口。只向各用例注入所需能力，禁止把整個 AppState 傳進核心 |
| src/app/database.rs、server.rs、maintenance.rs | 管理連線池與 migration 入口、伺服器啟停及背景清理。Schema 初始化與驗證實作留在 src/database.rs |
| src/app/router.rs、middleware.rs、health.rs | 組裝路由與具體 adapter、套用授權與請求追蹤、執行就緒探測。業務路由整組套用 `Cache-Control: no-store`，包含錯誤回應。就緒探測和未匹配路徑不套用 |
| src/app/bootstrap.rs | 組裝第一位管理員命令，交由 roles 執行提升交易 |
| src/request.rs | 共用 HTTP 請求檢查與 `RequestDeadline`。Handler 從請求取得期限，無須依賴 app |
| src/extractors/、src/auth/session.rs | 身分與權限的 HTTP 整合，詳見 2.1 |
| migrations/、tests/ | schema、種子與跨模組驗收。純規則測試放在所屬模組 |

**型別與錯誤邊界**　以註冊為例，`auth/dto.rs` 定義 RegistrationRequest、UserResponse，`auth/model.rs` 定義 Registration，`users/model.rs` 定義 User。資料庫查詢列留在 adapter 內。驗證與註冊錯誤定義在 `auth/error.rs`，由 `auth/http.rs` 透過 `From` 或明確的映射轉成 HttpError。只有單一實作使用的輔助型別可留在原檔，例如交易重試狀態、Handler 狀態、ConfigError 與 DatabaseError。

**介面取捨**　核心只依賴自己需要的操作。資料庫以用例為單位定義窄 port，例如建立帳號並附加預設角色的單一原子操作。使用 Rust trait 或可注入函式，禁止在核心簽名中暴露 PgPool、SQLx Transaction、Axum、Session 或 HTTP status。雜湊器等 I/O 邊界傳入必要能力，純資料轉換直接使用型別建構或 From/TryFrom。沒有獨立規則的讀取可由 HTTP 呼叫查詢 port，省去空轉的 Service。禁止通用 CRUD 基底、每層對應一個 trait、獨立 Mapper 階層與 DI 容器。

**交易如何跨模組**　應用服務定義哪些效果必須一起完成，PostgreSQL adapter 負責實際 BEGIN、鎖定、COMMIT 與 ROLLBACK。跨模組交易放在發起用例的 adapter，呼叫各資料擁有者限定可見的 SQL 函式，共用同一交易連線。這些低階函式不可另取連線或自行提交。若需鎖後再判斷，adapter 將最新狀態交給同一個純 policy 函式，拒絕時回滾。禁止把規則複製成第二份 SQL 判斷。資料庫約束保留為最後防線。

**範例**　註冊 DTO 先轉為合法 Email 與密碼輸入，auth service 在交易外完成雜湊，再呼叫原子註冊 port。auth 的 PostgreSQL adapter 依序呼叫 users 寫入帳號、roles 附加 User。第二步失敗時查不到半成品帳號。回傳公開使用者資料，Handler 負責轉為 201。此流程不需要事件匯流排。

### 2.1 身分驗證與授權的交界

第一版只接受 Session。以「讀取使用者列表」為例，請求依序經過以下步驟。

1. **確認身分**　`src/auth/session.rs` 負責讀寫、輪換與清除 Session。`src/extractors/current_user.rs` 呼叫認證模組，完成第 5 節的期限、帳號與版本檢查後，產生 `CurrentUser`。同一請求只驗證一次，可透過 request extensions 共用已驗證的結果。
2. **核對權限**　路由宣告需要 `users.read`。`src/extractors/require_permission.rs` 取得已驗證的 CurrentUser，將操作者 ID 與權限代碼交給 permissions 模組。缺少權限回 403。不得從 Cookie、Session 或請求 body 取得角色清單。
3. **執行操作**　受保護的業務 Handler 透過 CurrentUser 取得操作者，將必要的 ID 與輸入交給 Service。路徑中的 `{id}` 是目標資源，不能當作操作者。涉及管理寫入時，Service 仍須依第 4 節在交易內重查資格。

```rust
// 這是業務 Handler 可見的身分契約。只允許認證流程建立此值。
pub struct CurrentUser {
    pub id: Uuid,
}
```

CurrentUser 不實作從客戶端輸入反序列化的功能，不含憑證、版本、角色或權限。`GET /auth/me` 的 Me 是獨立回應 DTO，透過查詢組裝。登入和登出由 auth 自行處理，保留公開登入及重複登出的行為。

除啟動時安裝 middleware、初始化儲存與清理工作外，Session 套件的使用集中於 auth 的 HTTP 整合與身分驗證 Extractor。業務 Handler、權限判定、Service 及業務 Repository 不得依賴 Session、Cookie、Bearer 或 JWT 型別。第一版不建立 Authenticator trait、策略工廠或空的 JWT 模組。

### 2.2 未來加入 JWT 時的改動範圍（本版不實作）

| 項目 | 未來處理方式 |
|---|---|
| 身分驗證 | 新增 JWT 驗證流程，通過後產生相同的 CurrentUser。若兩種憑證並存，各路由明定接受的類型，拒絕有歧義的雙憑證請求 |
| 既有業務 | 保留業務 Handler、Service、資料表與 RBAC 查詢。使用者角色仍以 PostgreSQL 為準 |
| 登入與登出 | 另行設計簽發、有效期限、撤銷、金鑰管理和用戶端更新流程。按需求決定是否加入 Refresh Token |
| 即時撤銷 | 若要求停用或改密碼立即生效，每次驗證仍須核對最新帳號狀態及 auth_version。僅檢查簽章與到期時間無法得知資料庫中的版本變化 |

### 2.3 舊版專案升級

全新專案直接建立 `users.auth_version`。已使用 v1.1 的專案無需再次遷移。若可停機升級，先停止所有舊程序。若已套用 v1 的 `session_version`，新增 migration 重新命名欄位並保留現值，不改寫已執行的 migration。同步更新 SQLx 查詢、Rust 欄位、Session 鍵名及測試。舊 Session 缺少新鍵時一律失效並要求重新登入，切勿以 0 代替缺值。既有帳號與角色均保留。

**若需滾動升級**　禁止在舊版尚在運行時直接改名。先加可空 auth_version，以暫時的資料庫觸發器在同一列同步兩欄，任一版本更新都保留兩者最大值。分批回填並驗證相等後再設 NOT NULL，部署新版本。混合期新登入同時保存兩個 Session 鍵，若新鍵缺失則要求重新登入。切換前驗證舊版能讀取混合期資料。回滾期間保留雙欄同步，禁止恢復舊版本計數。待舊程序退場且回滾期與舊 Session 最長期限都結束後，再移除相容程式、觸發器與舊欄。若無法完整測試混合版本，安排停機切換。

## 3. 資料模型

五張業務表。所有 ID 使用 UUID，時間使用 TIMESTAMPTZ，對外輸出 RFC 3339 UTC。除標記可空外一律 NOT NULL。

| 表 | 欄位與約束 |
|---|---|
| users | id PK、email TEXT UNIQUE、password_hash TEXT、is_active BOOLEAN 預設 true、auth_version BIGINT 預設 0、created_at、updated_at |
| roles | id PK、name TEXT、description TEXT 可空、created_at、updated_at。建立 lower(name) 唯一索引 |
| permissions | id PK、name TEXT UNIQUE、description TEXT 可空 |
| user_roles | user_id FK → users、role_id FK → roles，複合 PK (user_id, role_id) |
| role_permissions | role_id FK → roles、permission_id FK → permissions，複合 PK (role_id, permission_id) |

- Email 輸入去前後空白，第一版只接受有效 ASCII Email，最長 254 字元，統一小寫後查詢及保存。用資料庫約束保證正規化及唯一性。重複註冊依唯一約束回 409，這會透露帳號是否存在。
- 角色名稱去前後空白後為 1–64 字元，描述最多 500 字元。維護 updated_at。將 user_roles(role_id) 和 role_permissions(permission_id) 加上反向索引。
- 刪除使用者時級聯刪除其關聯。角色仍有人使用時以 FK RESTRICT 阻止刪除。刪除未使用角色時級聯移除 role_permissions。權限目錄由 migration 維護。
- Session 表交給所選 SQLx store 的 migration 管理。明確指定由啟動流程或單獨命令執行，測試環境也要初始化。定期清理過期列，驗證期限不依賴清理排程。
- 所有集合替換先去重、驗證完整 ID 集合，任一 ID 無效即整筆回滾。兩次相同 PUT 結果一致。

**auth_version 的用途**　此值代表帳號層級的登入版本。改密碼或停用時遞增，撤銷該帳號所有舊登入。單一裝置登出只刪除該 Session。角色與權限變更不遞增版本，下一次請求直接套用最新權限。

## 4. RBAC 與第一位管理員

內建角色使用 migration 固定 UUID，程式以固定 ID 辨識。User 為註冊預設，沒有管理權限。Admin 透過 role_permissions 明確取得全部權限。新增權限時同一份 migration 補上 Admin 關聯。禁止透過 API 改名、刪除或修改這兩個角色的權限。

| 可交給自訂角色 | 僅限內建 Admin |
|---|---|
| users.read、roles.read、permissions.read | users.update、users.assign_roles、roles.create、roles.update、roles.delete |

這項限制讓第一版無需處理多層管理權委派。任何自訂角色收到右欄權限的設定請求都回 403。一般業務路由依權限代碼判斷，管理寫入另外核對內建 Admin 身分。不得信任前端傳來的操作者、角色名稱或權限。

**初始化**　先註冊普通帳號。提供本機管理命令 `cargo run --bin bootstrap-admin -- <user-uuid>`，由有資料庫存取權的維運者核對本人註冊回傳的 UUID 後執行。只允許提升已存在且啟用的使用者。取得 Admin 角色列鎖後，若目標已是 Admin 則成功返回，若已有其他啟用中的 Admin 則拒絕。禁止把第一個註冊者自動升級，也不提供公開初始化 API 或預設密碼。

**管理寫入**　所有角色指派、啟停和初始化都在交易中先鎖定同一 Admin 角色列，再讀取操作者最新資格及目標狀態。禁止自行停用或修改自己的角色，必須始終保留至少一位啟用中的 Admin。其他管理寫入也在交易內重查操作者資格。角色權限替換鎖定目標角色，避免兩次替換混合。角色移除只影響該角色授予的權限。

## 5. 登入生命週期

1. **註冊**　只收 email 和 password。密碼 15–128 個 Unicode 字元，允許空白，不 trim、不截斷。採 Argon2id，每次使用隨機 salt，儲存 PHC 字串。起始參數 m=19456 KiB、t=2、p=1，依實機負載調整。使用有並行上限的 blocking 工作執行雜湊與驗證，避免佔用 async runtime。
2. **登入**　依正規化 email 查詢。未知帳號用預建的假雜湊走相同驗證流程。未知、停用、密碼錯誤統一 401。驗證後確認帳號仍啟用且版本未變，清除舊登入資料並輪換 Session ID。儲存 user_id、登入時的 auth_version 及 issued_at。後兩者用來撤銷舊登入、限制最長登入時間。不得保存角色、權限或密碼。
3. **受保護請求**　從 Session 解析身分，確認未逾期、帳號啟用且版本相符。從 PostgreSQL 查當前授權，可用 EXISTS 或單次 JOIN 取得去重權限。同一請求可重用結果。未登入回 401，已登入但缺權限回 403。資料庫故障回 5xx 並拒絕操作。提交權限變更後，下一個請求必須看到新結果。
4. **期限**　以最後有效活動起算 24 小時，成功讀取受保護資源也應續期。確認所選套件對唯讀請求是否更新儲存期限，必要時明確續期。每次另檢查 issued_at，滿 7 天強制失效，不得隨活動重設。過期或版本不符時清除 Session。
5. **登出**　刪除當前伺服器端 Session 並以同名同路徑清除 Cookie。已無 Session 也回 204。其他裝置保留登入。驗證並行請求的續期寫入不會重建已登出的 Session。
6. **改密碼**　驗證 current_password 後，以版本條件原子更新雜湊並遞增 auth_version，清除當前 Session。若版本已改變，拒絕舊請求。其他裝置下一次請求得到 401。停用帳號時也在同一交易遞增版本，重新啟用不得復活舊登入。

### 瀏覽器與請求防護

- 正式環境只用 HTTPS，Cookie 採 HttpOnly、Secure、SameSite=Lax、Path=/，不設定 Domain。純 HTTP 僅在明確的 localhost 開發設定允許關閉 Secure。
- 所有 POST、PUT、PATCH、DELETE 包含登入和登出都要求 `Origin` 完整匹配設定的來源（含協定及連接埠）且帶 `X-CSRF-Protection: 1`。缺失、null 或不符回 403。此固定標頭用於強制跨來源預檢，搭配嚴格來源檢查。預設不開跨來源 CORS。有 body 時只接受 application/json。GET 不改業務資料。
- 註冊與登入先限流再執行雜湊。起始值為每 IP 每分鐘 30 次、每個登入 email 每分鐘 10 次。超限回 429 與 Retry-After。限制記憶體鍵數並定期清理。僅信任明確設定的反向代理所提供的來源 IP。
- 不記錄密碼、雜湊、原始 Cookie、Session ID 或完整請求內容。個人與認證回應設 Cache-Control: no-store。錯誤只輸出穩定代碼及安全訊息。

### 5.1 一致性、重送與失敗處理

帳號、角色與權限以主庫已提交資料為準。只有 Session 過期列清理、指標匯出等工作允許延後。任何已過期憑證都必須在請求中拒絕。不可用延遲副本或過期快取決定授權。

| 操作 | 重送與失敗語意 |
|---|---|
| 註冊、建立角色 | 唯一鍵防重。回應遺失後重送可能收到 409，不能將衝突當作已驗證成功。登入與建立類 POST 不自動重播 |
| 啟停、角色或權限替換 | 交易內鎖定目標，重新驗權，按目標狀態寫入。相同狀態直接成功，不重複遞增版本或發出變更紀錄。後續若已有他人修改，先重讀再決定是否重送 |
| 刪除角色、登出 | 再次刪除可回 404，登出仍回 204。若無法確認伺服器端撤銷，回 503 並提示重試，不宣稱登出成功 |
| 修改密碼 | 雜湊與版本同時提交，提交後再清除 Session。即使清理失敗，舊版本仍無效。記錄清理失敗，要求重新登入，不再重做密碼變更 |
| 登入 | Session 持久化成功後才回登入成功。失敗不發可用 Cookie。回應逾時後由客戶端重新確認登入狀態 |

只對已知已回滾的序列化失敗或死鎖（40001、40P01），在請求時限內以帶隨機抖動的退避最多重試兩次。重跑整筆交易與授權判斷。唯一鍵衝突、權限拒絕、提交結果不明皆不自動重試。提交結果不明時標記 outcome_unknown，透過 request_id 追查並重新查詢實際狀態。交易內不得呼叫外部網路服務。

### 5.2 可觀測性、隔離與部署

**請求追蹤**　入口產生 request_id，以 X-Request-ID 回傳，包含錯誤回應。只接受可信代理驗證過的追蹤上下文。以 tracing span 串聯 HTTP、用例、SQL 與重試，跨非同步任務傳遞 trace_id。獨立清理工作建立自己的 run_id 與 trace_id。若日後新增外部呼叫，沿用同一追蹤上下文。

**結構化日誌**　記錄 route 模板、method、status、duration_ms、request_id、trace_id、operation、outcome、error_code、retry_count。登入失敗、拒絕授權及管理變更均需記錄。管理變更在提交後記錄操作者與目標 UUID、動作及必要的狀態差異，限制存取與保留期限。禁止記錄 Email、密碼、Cookie、token、原始 SQL 參數與連線字串。

**指標**　追蹤各路由的請求量、401/403/429/5xx 比率、延遲 p50/p95/p99、連線池等待與逾時、雜湊工作並行量及等待時間、交易重試與清理失敗次數。使用低基數標籤，UUID 和原始 URL 不作標籤。可由結構化日誌統計，無需增加公開端點。尚無 Queue，日後引入時再加積壓量與最老訊息年齡。

**隔離與降級**　以下為開發起始值，依壓測校準。整體請求 10 秒，取連線 1 秒，單條 SQL 3 秒，鎖等待 1 秒，重試共用剩餘時間。雜湊以獨立 semaphore 限制，依可用記憶體和 CPU 決定上限。等待雜湊時不得持有 DB 連線，阻塞工作完成前不得釋放許可。容量耗盡快速回 503，個別來源超限回 429。資料庫或 Session store 故障時拒絕受保護操作，禁止降級為匿名放行。清理工作限制批次，匯出故障不得無限堆積或阻塞登入。

**信任邊界**　瀏覽器 → HTTPS 反向代理 → 私有 Axum 程序 → 非公開 PostgreSQL。單機開發可省略代理。代理覆寫轉送標頭，應用只信任已設定的代理位址。資料庫分開 migration、runtime 和維運權限，runtime 僅有必要 DML，permissions 目錄唯讀。正式環境由部署流程執行業務與 Session schema 初始化，避免授予 API 建表權限。管理命令不掛 HTTP。未來如有 Webhook，先驗簽、檢查重放與輸入 schema，再進入用例。

**設定與生命週期**　密鑰由部署環境或祕密管理工具注入，範例只放假值。連線、來源、Cookie、限流、逾時與並行上限均於啟動驗證，變更需重啟。角色、權限及停用狀態於提交後下次請求生效。啟動先檢查 schema 與 DB 就緒，再接流量。關閉先停止接新請求，限時排空進行中交易並關閉連線池。

### 5.3 相容性與演進

- **資料庫**　有混合版本時採 Expand–Migrate–Contract。先加相容欄位，部署相容讀寫、分批回填並核對，切換讀取後保留舊欄位到回滾期結束，最後另版移除。回滾先切回相容程式，勿直接刪除新資料。登入撤銷版本不得倒退，特殊情況見 2.3。
- **HTTP**　保持既有欄位和語意。回應新增欄位時確認舊客戶端能忽略。由於輸入拒絕未知欄位，先升級所有伺服器，再啟用新客戶端欄位。回滾順序相反。破壞性變更使用新版本與退場期限。
- **未來事件**　確定有非同步消費者才增加事件。契約含 event_id、schema_version、occurred_at、trace_id。先升級消費端再切換產生端，依事件 ID 去重。若要求與資料庫寫入同步保證投遞，採 Transactional Outbox。第一版不建事件表或 Queue。

### 5.4 半年後需求翻倍、流量五倍時先檢查什麼

最先驗證的假設是登入高峰與一般授權查詢能共用單機資源。這是待驗證的容量假設。以上線前實測流量或明確記錄的測試基準為 1 倍，在相同硬體比較 1 倍與 5 倍，分別測登入突增、一般讀取、管理寫入混合負載。記錄資料量、併發、持續時間、p95/p99、錯誤率及飽和資源。

| 觀察到的訊號 | 優先處理 |
|---|---|
| 登入等待上升，其他查詢仍快 | 先調整雜湊隔離及入口限流，保留密碼強度 |
| DB 等待與每請求 SQL 次數升高 | 檢查 Session 續期頻率、重複授權查詢、索引與執行計畫。先消除同一請求的重複讀取 |
| Admin 列鎖等待升高 | 縮短交易，重新驗證鎖定範圍，保留最後一位管理員的並行測試 |
| 需要多副本 | 先解決單程序限流無法全域生效、總連線預算與清理工作重疊，再擴展同一單體 |
| 新功能反覆改動同一批模組 | 檢查契約與資料擁有權。只有獨立部署、擴展或故障隔離需求明確時才評估拆服務 |

## 6. HTTP 契約

路徑直接掛在根目錄。下表的欄位均為 JSON，id 代表 UUID。PUT 是完整替換，省略集合欄位回 422。PATCH 只更新列出的可寫欄位，空物件回 422。

| 方法與路徑 | 要求 | 輸入 | 成功 |
|---|---|---|---|
| POST /auth/register | 公開 | email, password | 201 User |
| POST /auth/login | 公開 | email, password | 200 Me + Cookie |
| POST /auth/logout | 可重複 | 無 | 204 |
| GET /auth/me | 登入 | 無 | 200 Me |
| PUT /auth/password | 登入 | current_password, new_password | 204 |
| GET /users | users.read | 分頁 | 200 User 列表 |
| GET /users/{id} | users.read | 無 | 200 User 及 role_ids |
| PATCH /users/{id} | users.update | is_active 布林值 | 200 User |
| PUT /users/{id}/roles | users.assign_roles | role_ids 陣列 | 204 |
| GET /roles | roles.read | 分頁 | 200 Role 列表 |
| GET /roles/{id} | roles.read | 無 | 200 Role 及 permission_ids |
| POST /roles | roles.create | name, description 可省略 | 201 Role |
| PATCH /roles/{id} | roles.update | name 或 description | 200 Role |
| DELETE /roles/{id} | roles.delete | 無 | 204 |
| PUT /roles/{id}/permissions | roles.update | permission_ids 陣列 | 204 |
| GET /permissions | permissions.read | 無 | 200 Permission 陣列 |

- User 回傳 id、email、is_active、created_at、updated_at。Me 在 User 上增加 roles 與 permissions，皆為排序去重後的名稱陣列。Role 回傳 id、name、description、is_builtin。Permission 回傳 id、name、description。
- 使用者角色替換時永遠保留 User。傳空陣列表示只留 User。自訂角色的 permission_ids 空陣列會清除全部權限。description 傳 null 可清空。
- 分頁用 page 和 per_page，從 1 開始，每頁預設 20、最多 100，超界回 422。依 created_at、id 升序，回傳 items、page、per_page、total。
- 錯誤格式範例 `{"error":{"code":"permission_denied","message":"權限不足"}}`。204 不回 body。

| 狀態 | 使用時機 |
|---|---|
| 400 / 415 / 422 | 格式損壞 / 媒體類型錯誤 / 欄位、ID 集合或新密碼不合法 |
| 401 | 登入失敗、Session 無效或已撤銷 |
| 403 | 權限不足、來源檢查失敗、禁止操作內建角色、改密碼時舊密碼錯誤 |
| 404 | 已通過授權但路徑指定的資源不存在 |
| 409 | 唯一值衝突、角色仍使用中、管理員保護或版本衝突 |
| 429 / 500 / 503 | 超出限流 / 未預期錯誤 / 依賴服務暫時無法使用 |

### OpenAPI 3.1 契約

以 `utoipa` 從 HTTP 邊界的 DTO 與操作宣告產生 OpenAPI 3.1，以 `utoipa-swagger-ui` 提供開發介面。OpenAPI 型別與註解限於 HTTP DTO、Handler 與 app 組裝層。業務型別、純規則、用例與 PostgreSQL adapter 維持既有依賴方向。匯出程式與開發文件路由共用同一個產生器。

- 列出上表全部 16 個業務操作及公開的 `GET /ready`，後者回 200 `{"status":"ready"}` 或 503。每個操作有唯一 `operationId`，描述實際路徑與查詢參數、JSON 請求與回應、必填與可空欄位、限制、適用的成功與錯誤狀態，以及安全的範例。登出與刪除角色不宣告 `requestBody`，並註明非空內容回 422。204 不宣告回應內容。
- 以 `apiKey`、`in: cookie` 描述 `latch_session`，逐一標示需要登入的操作。註冊、登入與就緒探測公開，登出接受無 Session 的請求。說明登入設定與登出清除 Cookie 的 `Set-Cookie` 行為，以及改密碼清除 Cookie 的行為。列出每個 RBAC 操作所需的權限代碼與管理寫入另需內建 Admin 的限制。
- 所有 POST、PUT、PATCH、DELETE 說明第 5 節的 `Origin` 限制並宣告必填 `X-CSRF-Protection` 標頭，其值為 `1`。對應實際回應宣告共用 `error.code`、`error.message` JSON 結構、穩定錯誤代碼範例、413 等適用限制，以及 429 的 `Retry-After`。說明請求追蹤與業務回應 `Cache-Control: no-store`。範例使用虛構資料，不含真實憑證或內部欄位。
- `APP_ENV=development` 時掛載 `/swagger-ui/` 與 `/api-docs/openapi.json`。Swagger UI 的 Try it out 使用同源相對 URL，瀏覽器管理 HttpOnly Cookie 與 `Origin`，互動請求帶固定 CSRF 標頭並接受現有驗證、授權及限流。預設與明確 `APP_ENV=production` 均不掛載文件路由，兩個入口、別名及 UI 靜態資源皆回現有 404。文件路由不列入 API 操作。
- 提交可重現的契約快照 [contracts/openapi.json](../../contracts/openapi.json)。在相依套件可用的環境中，以 `cargo run --locked --example export_openapi > ../contracts/openapi.json` 離線產生，不需啟動伺服器、連接資料庫或取得部署設定。維護 HTTP 契約時同步重新產生快照。

## 7. 本地實作順序

每階段完成後執行相關測試，保持可編譯。下列命令是待實作專案應提供的介面。先確認使用專用開發或測試資料庫，勿重設既有資料庫。

| 階段 | 實作 | 驗收 |
|---|---|---|
| 1. 基礎 | 設定、PgPool、錯誤映射、migration、種子資料 | 空庫可初始化，重啟不重複建角色。權限目錄與程式常數一致 |
| 2. 註冊 | DTO、密碼處理、帳號與預設角色交易 | 並行註冊同一 email 只有一次 201。角色寫入失敗不留下帳號 |
| 3. 登入 | Cookie、Session、CurrentUser、登出、改密碼、CSRF、限流 | 完成下方冒煙測試。舊 Session ID 無效 |
| 4. RBAC | bootstrap-admin、權限查詢、讀取 API | 普通帳號 403，管理員 200，未登入 401 |
| 5. 管理 | 角色 CRUD、角色及權限替換、啟停 | 通過下方權限變更、越權與交易測試 |
| 6. OpenAPI | OpenAPI 3.1 產生器、可重現的快照及限定開發的 Swagger UI | 通過下方 OpenAPI 驗收 |

### 設定與品質檢查

提供 [backend/.env.example](../../backend/.env.example)，至少記錄 DATABASE_URL、TEST_DATABASE_URL、APP_ORIGIN、BIND_ADDR、COOKIE_SECURE、APP_ENV。預設只監聽 127.0.0.1:3000。測試不得回退到正式或開發資料庫。實際 .env 不進版控。README 說明如何建立資料庫、安裝相容的 SQLx CLI、初始化 Session 表、啟動 API 與提升管理員。

```bash
# 先載入本地環境變數，並確認 DATABASE_URL 指向專用開發庫
cargo sqlx migrate run
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo clippy --lib --bins -- -D clippy::missing_docs_in_private_items
cargo test --all-targets
cargo test --doc
RUSTDOCFLAGS="-D warnings -D missing_docs" cargo doc --no-deps --document-private-items
cargo run --bin server
```

Rustdoc 使用英文。Clippy 檢查函式庫與執行檔的私有項目是否有文件，審查時再核對說明與實作。以 `cargo test --doc` 單獨驗證範例，產生文件時包含私有項目，並將警告與缺少公開文件視為錯誤。閱讀方式見 [README](../../README.md#閱讀英文-rustdoc)。

### 冒煙測試

同一個 Bash 終端執行。使用全新開發庫或更換範例 email，啟動設定須允許本機 HTTP，APP_ORIGIN 設為下方 base。以下密碼只用於本地測試。

```bash
base=http://127.0.0.1:3000
jar=$(mktemp)
headers=(-H "Origin: $base" -H 'X-CSRF-Protection: 1' -H 'Content-Type: application/json')
body='{"email":"reader@example.test","password":"local-only-example-1234"}'

curl -i "${headers[@]}" -d "$body" "$base/auth/register"  # 201
curl -i "${headers[@]}" -c "$jar" -d "$body" "$base/auth/login"  # 200
curl -i -b "$jar" "$base/auth/me"  # 200
curl -i -b "$jar" "$base/users"  # 403
curl -i "${headers[@]}" -b "$jar" -X POST "$base/auth/logout"  # 204
# 刻意保留原 jar，重送舊 Cookie 驗證伺服器已撤銷
curl -i -b "$jar" "$base/auth/me"  # 401
rm -f "$jar"
```

### 必須通過的整合測試

使用真實 PostgreSQL、隔離測試資料與獨立 Cookie jar。測試時間透過可控制的時間值或短期限設定推進。

- [ ] **身分邊界**　以操作者 ID 和權限代碼直接測試 RBAC，無需建立 Session。HTTP 整合測試確認無憑證或只送 Bearer 時回 401，合法 Session 缺權限時回 403。檢查業務模組沒有匯入 Session 套件。
- [ ] **登入版本**　缺少 auth_version 或版本不符一律回 401。角色變更後仍能取得 Me。若從舊版升級，以非零版本確認 migration 保留原值，舊 Cookie 失效後可重新登入。
- [ ] **完整授權流程**　建立 A、B，僅提升 A。A 建立 Reader，查詢權限目錄取得 users.read 的 UUID，指派給 Reader，再把 Reader 指派給 B。B 原本 GET /users 回 403，同一 Session 改回 200。A 清空 Reader 權限後，B 下次請求回 403，GET /auth/me 仍回 200。
- [ ] **多角色**　兩個角色都授予 users.read，移除其中一個仍能讀取。移除最後一個才回 403。
- [ ] **帳號與登入**　停用、重新啟用後舊 Cookie 仍無效。兩個裝置登出其中一個不影響另一個。改密碼後兩個裝置均失效，只有新密碼能登入。
- [ ] **期限**　閒置滿 24 小時失效。每 12 小時讀取一次可持續登入到第 7 天，滿 7 天即失效。登出與舊請求續期並行時，舊 Cookie 不得重新取得存取權。
- [ ] **權限防護**　公開註冊夾帶 role_ids 被拒絕。一般使用者不能自行提升。Admin 不能將管理寫入權限交給自訂角色、修改內建角色或停用自己。兩位 Admin 同時嘗試停用對方，至少保留一位啟用的 Admin。
- [ ] **一致性**　替換集合包含不存在的 UUID 時原集合不變。刪除仍在使用中的角色回 409。並行替換不可產生混合結果。
- [ ] **HTTP 防護**　錯誤 Origin、缺少自訂標頭、表單提交均被拒絕。涵蓋登入及登出。驗證正式 Cookie 屬性、限流及敏感欄位不出現在回應或日誌。

### OpenAPI 驗收

- [x] CI 以 OpenAPI 3.1 驗證文件結構及 `$ref`，核對 17 個方法與路徑組合、唯一 `operationId`、Cookie 安全宣告、權限、CSRF 和回應格式。離線重新匯出並逐位元組比對已提交快照，有漂移即失敗。
- [x] CI 用真實專用 PostgreSQL 驗證實際路由。開發模式的 JSON 與快照一致，UI 及靜態資源可載入。預設及明確正式模式下文件入口與靜態資源均回 404，業務路由與 `/ready` 沿用既有回應。用實際 HTTP 回應核對代表性的成功、驗證、授權與錯誤編碼。
- [x] 以開發環境的瀏覽器從 Swagger UI 完成註冊、登入、`GET /auth/me` 及登出。檢查同源 Cookie 生效，缺失 CSRF 標頭回 403，登出後再查 `GET /auth/me` 回 401。確認 UI 無須手動讀取或輸入 Session Cookie。

### 每次變更的架構審查

從受影響的 HTTP 或 CLI 入口追到用例、規則與資料存取，再沿成功和失敗路徑核對回應。審查須超出差異範圍，查閱受影響模組及其呼叫端、依賴與 `app` 的相關組裝。逐項回答下列問題，記錄實際查閱的檔案與行號、型別、函式或測試作為結論依據。發現既有問題也要記錄位置、影響及修正建議。

- [ ] **單一職責**　檔案、型別或函式是否因不同原因而需要修改？例如路由組裝、請求追蹤與服務關閉是否各有清楚的責任歸屬？
- [ ] **累積複雜度**　歷次修改是否讓條件分支、執行順序或共享狀態難以追蹤？依實際控制流與耦合判斷，避免以行數設門檻。
- [ ] **依賴方向**　匯入與呼叫是否符合第 2 節？例如 HTTP handler 若從 `app` 匯入共用請求期限，就反向依賴了組裝層。
- [ ] **重複知識**　同一規則或清單是否由多處維護？例如業務路由組裝與快取中介層各列一份路徑，新增端點時就可能漏套 `no-store`。
- [ ] **變更成本**　以一項具體的後續變更（如新增業務端點）走查，必須同步修改哪些檔案與測試？哪些同步修改源於責任分散或依賴耦合？
- [ ] **全局架構**　沿完整用例檢查本次變更及受影響的既有結構，是否仍符合第 2 節的分層、資料擁有權與組裝邊界？

- [ ] **職責與依賴**　Model、DTO、業務錯誤、純規則和用例是否依第 2 節分檔？具體 adapter 是否在組裝時注入？檢查核心的匯入與簽名，確認沒有依賴 HTTP、Session 或 SQLx，也沒有為分檔新增多餘的抽象。
- [ ] **資料與交易**　逐一核對寫入者和資料擁有者。跨模組寫入是否共用同一交易？鎖定、重新驗權、回滾與重試是否維持用例要求？純規則是否只有一份？
- [ ] **公開契約與失敗路徑**　檢查模組可見性、Row 到 Model 再到 DTO 的欄位，以及底層錯誤到業務錯誤再到 HTTP 的轉換。確認私有資料、憑證與底層錯誤細節不會出現在回應或日誌。
- [ ] **可驗證性**　純規則能否獨立測試？用例是否能注入失敗的 port？交易與 HTTP 契約是否有真實 PostgreSQL 測試？重構時核對變更前後的成功與失敗行為。

### 架構與維運驗收

- [ ] 純 policy 測試無須啟動 Axum 或 PostgreSQL。檢查 service 與 policy 的依賴及公開簽名，沒有框架或儲存型別。用失敗的註冊 port 驗證服務錯誤處理，再以真實資料庫驗證原子性。
- [ ] 重送同一次停用只增加一次 auth_version。模擬已回滾的交易重試，確認重新驗權。模擬提交後斷線，確認沒有自動重播。
- [ ] 以回應的 X-Request-ID 找到請求、授權判定和資料庫耗時。確認錯誤日誌不含密碼、憑證、連線字串或原始請求。
- [ ] 模擬連線池耗盡、Session store 中斷及雜湊工作飽和。確認有界等待、受保護操作被拒、依賴恢復後可再次服務。
- [ ] 若既有專案需要遷移，演練所選升級及回滾路徑，確認舊 Session 在停用再啟用後仍失效。全新專案跳過舊版演練。
- [ ] 上線前依 5.4 在隔離環境記錄基準與五倍負載結果。無實測環境時只提供測試步驟與待驗證假設，禁止宣稱通過容量驗證。

## 8. 給本地 Codex 的執行指令

> 先閱讀這份規格、專案內的 AGENTS.md、Cargo.toml 及現有 migration。若為空目錄，建立單一 Rust 專案。先依第 2 節說明資料擁有權與依賴方向，再依第 7 節逐階段實作到驗收完成。從第一階段建立追蹤與設定驗證，每個寫入用例同步加入交易與失敗測試，最後驗證第 5 節的維運要求，保留既有使用者變更。每階段補測試並修復本階段錯誤。保持 HTTP、商業邏輯、SQL 分離。依第 2 節隔離 Session 並使用 CurrentUser，先確認第 2.3 節是否適用。第 2.2 節僅供未來規劃，不實作 JWT 或第二套登入機制。不要加入本規格範圍以外的服務或抽象層。若環境缺少 PostgreSQL，先完成可執行的驗證，清楚列出未執行的測試與原因。最後提供變更摘要、本機啟動方式、第一位管理員建立方式及實際測試結果。

## 9. 實作參考

- [tower-sessions 與 Axum](https://docs.rs/tower-sessions/latest/tower_sessions/) 及 [SQLx store](https://docs.rs/tower-sessions-sqlx-store/latest/tower_sessions_sqlx_store/)。選版時核對相容的 SQLx 與 tower-sessions-core，提交 Cargo.lock。
- [OWASP Session Management](https://cheatsheetseries.owasp.org/cheatsheets/Session_Management_Cheat_Sheet.html)
- [OWASP Password Storage](https://cheatsheetseries.owasp.org/cheatsheets/Password_Storage_Cheat_Sheet.html)
- [OWASP CSRF Prevention](https://cheatsheetseries.owasp.org/cheatsheets/Cross-Site_Request_Forgery_Prevention_Cheat_Sheet.html)
- [PostgreSQL 交易重試](https://www.postgresql.org/docs/current/mvcc-serialization-failure-handling.html)
- [OWASP Logging](https://cheatsheetseries.owasp.org/cheatsheets/Logging_Cheat_Sheet.html)

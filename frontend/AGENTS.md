# Latch 前端開發指引

本指引補充[根目錄開發指引](../AGENTS.md)，適用於 `frontend/` 及 `docs/frontend/`。

## 目錄分工

- `src/app/` 管理應用程式組裝、設定、provider 與路由。`src/pages/` 組裝各路由的畫面，`src/layouts/` 放共用頁面版型。
- `src/features/` 按登入、使用者、角色及權限維護功能。`src/shared/` 放共用 API 存取、元件、hooks、樣式、型別與工具。
- `public/` 放公開靜態資源，`tests/` 放前端測試。前端初始化時記錄工具與執行方式，後續沿用既有設定。

## API 整合

- 依[共用 OpenAPI 快照](../contracts/openapi.json)核對請求、回應及錯誤。API 使用同源相對 URL，由瀏覽器管理 HttpOnly Session Cookie。開發環境可用反向代理維持同源。
- 所有 POST、PUT、PATCH、DELETE 請求（含登入、登出）帶上 `X-CSRF-Protection: 1`，由瀏覽器提供同源 `Origin`。有請求本文時使用 `application/json`。防護細節見[後端規格](../docs/backend/spec.md#瀏覽器與請求防護)。

## 驗收與交接

- 前端工具鏈初始化後，每個里程碑執行專案既有的格式、靜態檢查、建置及測試指令，依受影響的功能補齊測試。
- 前端初始化時在 `docs/frontend/` 建立開發交接，依根目錄規則記錄進度與實際驗證結果。

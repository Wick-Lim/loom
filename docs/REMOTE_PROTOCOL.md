# Loom Native Remote Protocol (`/v1`)

본 문서는 `loom-vcs` CLI/데몬이 원격 저장소와 **Loom 원본 구조**(`CausalCapsule` DAG, `AstPatchRecord`, `VerificationProof`, `NegativeEdge`, Zstd-3 BLAKE3 CAS)를 무손실 동기화하기 위한 HTTP + SSE(Server-Sent Events) 계약(v1)을 정의합니다.

기본 레퍼런스 구현([`loom-server`](../crates/loom-server/src/lib.rs) / `loom serve`)과 동일한 계약을 따르면, 클라이언트 코드 수정 없이 Cloudflare Workers + Durable Objects + R2, AWS Lambda + S3 + Postgres 등 어떤 서버리스 환경에서도 호환되는 원격을 구축할 수 있습니다.

---

## 1. 원격 URL 형태 (Root & Subpath-Mounted)

클라이언트([`parse_remote_repo_url`](../crates/loom-core/src/remote.rs))는 두 가지 `http://` / `https://` URL 형태를 허용합니다.

1. **루트 마운트 형태** (기본 `loom serve` / 전용 도메인):
   - `https://loom.example.com/<repo>` 또는 `https://loom.example.com/<owner>/<repo>`
   - API base: `https://loom.example.com`
2. **서브패스 마운트 형태** (API Gateway, CloudFront, Workers Route, Reverse Proxy 뒤):
   - `https://app.example.com/api/loom/repos/<owner>/<repo>`
   - `https://api.example.com/prod/v1/repos/<repo>` (`/v1` 접미사는 자동 제거 후 재부착)
   - API base: `https://app.example.com/api/loom` (이후 모든 `/v1/repos/<slug>/*` 경로 앞에 유지됨)

- `<slug>`는 1~2 세그먼트(`<repo>` 또는 `<owner>/<repo>`)여야 하며 `.loom` 접미사가 있으면 제거해 정규화합니다.

---

## 2. 인증 및 보안 규칙

- `/healthz`를 제외한 모든 `/v1/*` 엔드포인트는 `Authorization: Bearer <TOKEN>` 헤더를 요구할 수 있습니다.
- 서버는 고정 시간 비교(`constant_time_eq`)로 토큰을 검증하며, 실패 시 `401 Unauthorized` + `WWW-Authenticate: Bearer realm="loom-server"`를 반환합니다.
- **Presigned CAS URL 보안:** 서버가 `upload_urls` 또는 `download_urls`(S3 / R2 등의 외부 Presigned URL)를 내려줄 때, 클라이언트는 **절대 Loom Bearer 토큰을 Presigned URL 요청에 전달하지 않습니다.**

---

## 3. HTTP 엔드포인트 목록

모든 JSON 오류 본문은 [`RemoteErrorBody`](../crates/loom-core/src/remote.rs) 스키마(`code`, `message`, `remote_head_capsule_id?`, `missing_cas_hashes?`)를 따릅니다.

| 메서드 및 경로 | 설명 | 주요 상태 코드 |
| :--- | :--- | :--- |
| `GET /healthz` | 서버 상태, 버전, `protocol_version`, `capabilities` 반환 | `200` |
| `GET /v1/repos/<slug>/info` | 저장소 존재 여부, `protocol_version`, `capabilities` (`presigned_cas`, `sse_events`, `max_body_bytes`), 브랜치 `refs`, 객체 수 조회 | `200`, `401` |
| `POST /v1/repos/<slug>/cas/has` | 클라이언트가 필요한 BLAKE3 해시 목록을 질의하고, 미보유 해시(`missing`) 및 선택적 `upload_urls` 반환 | `200`, `400`, `401`, `404` |
| `PUT /v1/repos/<slug>/cas/<hex>` | CAS 블롭 직접 업로드 (`Content-Type: application/zstd` 권장, 서버 측 BLAKE3 무결성 검증) | `200`/`201`, `400` (`hash_mismatch` / `invalid_zstd`), `401` |
| `GET /v1/repos/<slug>/cas/<hex>` | CAS 블롭 직접 다운로드 (`Accept: application/zstd` 시 Zstd 프레임 반환) | `200`, `401`, `404` |
| `POST /v1/repos/<slug>/push` | Fast-forward 검증(`expected_remote_head` 또는 `force=true`) 및 CAS 완결성 확인 후 캡슐·패치·실패 기억 원자적 커밋 | `200`, `409` (`non_fast_forward`), `422` (`missing_cas`), `400`, `401` |
| `POST /v1/repos/<slug>/pull` | 클라이언트 `known_*` ID/해시를 제외한 증분 캡슐·패치·실패 기억 및 `required_cas_hashes`(선택적 `download_urls`) 반환 | `200`, `400`, `401`, `404` |
| `GET /v1/repos/<slug>/events` | 저장소 변경 사항 실시간 SSE(`text/event-stream`) 스트림 및 `Last-Event-ID` 재연결 지원 | `200`, `401` |

---

## 4. Presigned Object Storage CAS 전송 확장 훅

서버리스 함수(Lambda, Vercel Functions, Workers 등)의 HTTP 요청 본문 크기/타임아웃 제한을 우회하기 위해 CAS 전송을 Object Storage(R2 / S3)로 오프로드할 수 있습니다.

- **업로드 (`CasHasResponse.upload_urls`):**
  - 키: 소문자 64자리 hex BLAKE3 해시
  - 값(`CasTransferTarget`): `{ "url": "...", "method": "PUT" | "POST", "headers": { ... }, "encoding": "zstd" | "identity" }`
  - `encoding` 기본값은 `"zstd"`(Zstd-3 압축 프레임 그대로 전송)이며 `"identity"` 지정 시 비압축 원본 바이트를 업로드합니다.
- **다운로드 (`RemotePullResponse.download_urls`):**
  - 동일한 `CasTransferTarget` 맵으로 제공되며, 클라이언트는 내려받은 바이트를 BLAKE3 해시로 검증한 뒤 로컬 `.loom/cas/`에 저장합니다.
- 서버가 `upload_urls` / `download_urls`를 생략(또는 특정 해시를 미포함)하면 클라이언트는 자동으로 `/v1/repos/<slug>/cas/<hex>` 경로로 폴백합니다.

---

## 5. 실시간 SSE 이벤트 규격 (`GET /v1/repos/<slug>/events`)

- **응답 헤더:** `Content-Type: text/event-stream; charset=utf-8`, `Cache-Control: no-cache`, `X-Accel-Buffering: no`
- **초기 코멘트 / 유지 핑:** 연결 직후 `: loom-events-ready\n\n`, 이후 주기적으로 `: keepalive\n\n` 전송
- **재연결 (`Last-Event-ID`):** 클라이언트가 `Last-Event-ID: <seq>` 헤더를 보내면 서버는 보존된 히스토리 버퍼에서 `seq > <seq>` 이벤트를 순서대로 재전송한 뒤 라이브 스트림으로 이어줍니다.
- **와이어 프레임 형식 (`RemoteEvent`):**
  ```text
  id: 1
  event: ref_updated
  data: {"id":"1","seq":1,"repo":"org/proj","timestamp_ns":1732300000000000000,"payload":{"type":"ref_updated","branch":"main","head_capsule_id":"cap-1","head_snapshot_cas":null,"accepted_capsules":1,"accepted_patches":2}}
  ```
- **지원 이벤트 타입 (`RemoteEventPayload`):**
  - `ref_updated`: `branch`, `head_capsule_id`, `head_snapshot_cas`, `accepted_capsules`, `accepted_patches`
  - `negative_edge_added`: `edge_id`, `failure_kind`, `touched_symbols`, `lesson_summary`
  - `heartbeat`: `server_time_ns`

---

## 6. 서버리스 백엔드 매핑 예시

| Loom 프로토콜 계층 | Cloudflare Workers 스택 | AWS Serverless 스택 | Vercel / Managed Postgres 스택 |
| :--- | :--- | :--- | :--- |
| **HTTP API & 인증** | Workers Router (`https://.../api/loom`) | API Gateway + Lambda | Next.js / Edge API Routes |
| **저장소 직렬화 락 & 원장** | 저장소 슬러그당 Durable Object (SQLite) | Postgres (`SELECT ... FOR UPDATE` / DynamoDB) | Neon / Supabase Postgres |
| **Zstd-3 CAS 블롭 (`upload_urls`/`download_urls`)** | Cloudflare R2 (Presigned URL) | Amazon S3 (Presigned URL) | S3 / Cloudflare R2 (Presigned URL) |
| **실시간 SSE (`events`)** | Durable Object WebSocket/SSE Stream | Lambda Response Streaming / 별도 Pub-Sub | Edge Runtime Stream + Redis/PG Notify |

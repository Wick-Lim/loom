# Project Loom (`loom-vcs`) 릴리즈 및 배포 가이드

이 문서는 GitHub Releases, Homebrew, npm/npx, Shell/PowerShell 인스톨러, Scoop, Winget, crates.io 전 채널에 `loom-vcs`를 배포하기 위한 일회성 사전 설정과 릴리즈 절차를 정리합니다.

---

## 1. 일회성 사전 설정 (최초 1회)

GitHub Actions 릴리즈 워크플로우([`.github/workflows/release.yml`](./.github/workflows/release.yml))는 아래 저장소 및 GitHub Secrets가 등록되어 있을 때 자동으로 각 패키지 매니저에 배포합니다. (특정 시크릿이 비어 있으면 해당 배포 잡만 안전하게 건너뜁니다.)

### 1.1. 외부 저장소 생성
1. **Homebrew Tap (`Wick-Lim/homebrew-tap`):**
   - GitHub에 공개 저장소 `Wick-Lim/homebrew-tap`을 생성합니다(빈 `README.md` 또는 `Formula/` 폴더 포함).
   - 이후 `brew install wick-lim/tap/loom-vcs`로 설치할 수 있습니다.
2. **Scoop Bucket (`Wick-Lim/scoop-bucket`, 선택):**
   - 공식 버킷 자동 업데이트를 원하면 공개 저장소 `Wick-Lim/scoop-bucket`을 생성합니다.
   - 또는 URL 직접 설치(`scoop install https://raw.githubusercontent.com/Wick-Lim/loom/main/packaging/scoop/loom-vcs.json`)만 사용할 수도 있습니다.

### 1.2. GitHub Repository Secrets 등록 (`Settings → Secrets and variables → Actions`)

| Secret 이름 | 발급처 및 필요한 권한 | 대상 잡 |
| :--- | :--- | :--- |
| `NPM_TOKEN` | npmjs.com Access Token (Automation 또는 Granular Access Token, `loom-vcs` 및 `loom-vcs-*` 쓰기 권한) | `publish-npm` |
| `CARGO_REGISTRY_TOKEN` | crates.io API Token (`publish-new` + `publish-update`) | `publish-crates` |
| `HOMEBREW_TAP_GITHUB_TOKEN` | GitHub PAT (`Wick-Lim/homebrew-tap` `Contents: Read and write` 권한) | `publish-homebrew` |
| `SCOOP_BUCKET_GITHUB_TOKEN` | GitHub PAT (`Wick-Lim/scoop-bucket` `Contents: Read and write` 권한) | `publish-scoop` |

> **참고 (npm 패키지 이름):** `loom-vcs` 및 6개 플랫폼 패키지(`loom-vcs-darwin-arm64`, `loom-vcs-darwin-x64`, `loom-vcs-linux-x64`, `loom-vcs-linux-arm64`, `loom-vcs-win32-x64`, `loom-vcs-win32-arm64`)가 현재 npm에서 사용 가능하므로 첫 `npm publish` 시 자동 등록됩니다. Trusted Publishing(OIDC)을 쓰려는 경우 첫 배포 이후 npm 패키지 설정에서 GitHub Repository(`Wick-Lim/loom`, `release.yml`)를 연동하면 됩니다.

---

## 2. 릴리즈 실행 절차

1. **버전 동기화 확인**
   - [`Cargo.toml`](./Cargo.toml)의 `[workspace.package] version` 및 `[workspace.dependencies]` 내 `loom-core`/`loom-vfs`/`loom-daemon`/`loom-server` `version`이 목표 버전(예: `0.1.0`)과 일치하는지 확인합니다.
   - 필요 시 `npm/*/package.json` 버전 동기화:
     ```bash
     node scripts/generate-manifests.mjs --version 0.1.0 --sync-npm-only
     ```
2. **릴리즈 태그 푸시**
   ```bash
   git tag v0.1.0
   git push origin main --tags
   ```
3. **자동 실행 내역 (`.github/workflows/release.yml`)**
   - **6개 타겟 크로스 빌드:** `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`
   - **GitHub Release 생성:** 아카이브 6종 + `SHA256SUMS.txt` + 실제 해시가 반영된 `loom-vcs.rb`, `loom-vcs.scoop.json` 자동 첨부
   - **npm 배포:** 플랫폼 패키지 6종 선배포 후 루트 패키지 `loom-vcs` 배포 (`--provenance` 포함)
   - **Homebrew / Scoop:** `Wick-Lim/homebrew-tap` 및 `Wick-Lim/scoop-bucket` 자동 커밋·푸시
   - **crates.io:** 의존성 순서(`loom-vcs-core` → `loom-vcs-vfs` → `loom-vcs-daemon` → `loom-vcs-server` → `loom-vcs`)로 순차 배포 (`loom-vcs-server`는 `loom-server` 바이너리 포함)
4. **(선택) 저장소 내 매니페스트 동기화 & Winget PR 제출**
   - 릴리즈 완료 후 GitHub Release에서 생성된 `SHA256SUMS.txt`를 내려받아 저장소 내 매니페스트를 실제 체크섬으로 업데이트할 수 있습니다:
     ```bash
     node scripts/generate-manifests.mjs --version 0.1.0 --checksums path/to/SHA256SUMS.txt
     ```
   - `packaging/winget/manifests/w/WickLim/LoomVcs/<VER>/` 파일들을 `microsoft/winget-pkgs`에 PR로 제출합니다(`wingetcreate submit`).

---

## 3. 공식 Homebrew Core 등재 절차 (`brew install loom-vcs`)

개인 Tap([`Formula/loom-vcs.rb`](./Formula/loom-vcs.rb))은 GitHub Releases 프리빌드 바이너리를 배포하여 `brew install wick-lim/tap/loom-vcs`를 지원합니다. 반면 **`brew install loom-vcs`**(Tap 접두사 없이 설치)를 지원하려면 공식 [`Homebrew/homebrew-core`](https://github.com/Homebrew/homebrew-core)용 **소스 빌드 포뮬러**([`packaging/homebrew-core/loom-vcs.rb`](./packaging/homebrew-core/loom-vcs.rb))를 제출해야 합니다.

### 3.1. 사전 자격 요건 (Homebrew/homebrew-core)
- **GitHub 인지도(Notability) 기준:**
  - **소유자/기여자 직접 PR 제출 (Self-submission):** **225+ Stars**, **90+ Forks**, 또는 **90+ Watchers** 중 하나 충족
  - **제3자 PR 제출:** **75+ Stars**, **30+ Forks**, 또는 **30+ Watchers** 중 하나 충족
- **기술/정책 요건:**
  - 이동하는 브랜치(`main`)가 아닌 **정식 릴리즈 태그 소스 타볼 + SHA-256 검증** 필수
  - `depends_on "rust" => :build`, `deny_network_access!`, `def fetch` (`*std_cargo_fetch_args`), `*std_cargo_args(path: "crates/loom-cli")` 기반 **오프라인 소스 빌드** 필수 (`cmake`/OpenSSL 미사용)
  - 오픈소스 듀얼 라이선스(`license any_of: ["MIT", "Apache-2.0"]`) 및 자체 업데이터(self-updater) 미사용

### 3.2. 포뮬러 생성 및 PR 제출 체크리스트
1. **릴리즈 태그 소스 타볼 SHA-256 계산 (`v0.1.0` 푸시 후 실행):**
   ```bash
   curl -fsSL https://github.com/Wick-Lim/loom/archive/refs/tags/v0.1.0.tar.gz | shasum -a 256
   ```
2. **소스 체크섬이 반영된 `homebrew-core` 포뮬러 생성:**
   ```bash
   node scripts/generate-manifests.mjs \
     --version 0.1.0 \
     --checksums path/to/SHA256SUMS.txt \
     --source-sha256 <SOURCE_SHA256>
   ```
   생성된 [`packaging/homebrew-core/loom-vcs.rb`](./packaging/homebrew-core/loom-vcs.rb)를 포크한 `Homebrew/homebrew-core` 저장소의 `Formula/l/loom-vcs.rb` 위치에 복사합니다.
3. **로컬 소스 빌드 · 기능 테스트 · 엄격 감사 (macOS / Linux):**
   ```bash
   HOMEBREW_NO_INSTALL_FROM_API=1 brew install --build-from-source loom-vcs
   brew test loom-vcs
   HOMEBREW_NO_INSTALL_FROM_API=1 brew audit --new --strict loom-vcs
   brew style loom-vcs
   ```
4. **PR 제출 규칙:**
   - 커밋 메시지: 단일 커밋 **`loom-vcs 0.1.0 (new formula)`**
   - `bottle do` 블록은 수동으로 추가하지 않습니다(Homebrew CI가 머지 시 자동 생성).
   - GitHub Actions macOS/Linux 보틀 빌드 및 테스트 통과 후 리뷰 승인 시 `brew install loom-vcs`가 활성화됩니다.

---

## 4. GitHub 저장소 이름을 `Wick-Lim/loom` → `Wick-Lim/loom-vcs`로 변경할 경우

현재 저장소 URL은 `https://github.com/Wick-Lim/loom`입니다. 만약 향후 GitHub 저장소 이름을 `Wick-Lim/loom-vcs`로 변경한다면 아래 위치를 함께 업데이트하세요.

- [`Cargo.toml`](./Cargo.toml): `repository`, `homepage`, `documentation`
- [`npm/loom-vcs/package.json`](./npm/loom-vcs/package.json) 및 6개 플랫폼 패키지의 `repository` / `homepage` / `bugs`
- [`npm/loom-vcs/bin/loom.cjs`](./npm/loom-vcs/bin/loom.cjs) 및 [`npm/loom-vcs/test/launcher.test.mjs`](./npm/loom-vcs/test/launcher.test.mjs)
- [`scripts/generate-manifests.mjs`](./scripts/generate-manifests.mjs) 기본 `--repo` 값 (`DEFAULT` 및 생성된 매니페스트)
- [`packaging/homebrew-core/loom-vcs.rb`](./packaging/homebrew-core/loom-vcs.rb)
- [`scripts/install.sh`](./scripts/install.sh) 및 [`scripts/install.ps1`](./scripts/install.ps1) 기본 `LOOM_REPO` 값
- [`README.md`](./README.md) 설치 URL

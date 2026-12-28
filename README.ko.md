# ssh-jumper

[English](README.md) · 한국어

ssh-jumper는 SSH를 통해 사설망 서비스에 접속하는 macOS 메뉴 막대 앱입니다. 로컬 포트 하나를 포워딩하거나 지정한 IPv4 대역의 TCP 트래픽을 SSH 호스트를 통해 보낼 수 있습니다. 프로필마다 경유 호스트, 제외 대역, DNS를 따로 설정할 수 있습니다.

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/ko-onboarding.png" alt="시작 안내: SSH 호스트를 고르고 대역 전체나 서비스 하나를 정합니다"></td>
    <td width="50%"><img src="docs/screenshots/ko-status.png" alt="연결된 상태 화면과 터널 지연 시간"></td>
  </tr>
  <tr>
    <td align="center">시작 안내</td>
    <td align="center">상태</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/ko-settings.png" alt="프로필마다 거치는 호스트와 접근 범위를 보여 주는 경로 지도"></td>
    <td width="50%"><img src="docs/screenshots/ko-traffic.png" alt="대역별, IP별 트래픽"></td>
  </tr>
  <tr>
    <td align="center">경로 지도</td>
    <td align="center">트래픽</td>
  </tr>
</table>

화면의 호스트와 트래픽은 예시 값입니다.

## 설치하기

Homebrew로 설치합니다.

```sh
brew install --cask x-mesh/tap/ssh-jumper
```

업그레이드는 `brew upgrade --cask x-mesh/tap/ssh-jumper`로 합니다. 앱은 ad-hoc 서명만 하고 Apple 공증을 받지 않았으므로, cask가 설치 후 quarantine 속성을 지웁니다.

## 소스에서 실행하기

macOS에 Xcode 명령줄 도구, 2024 에디션을 지원하는 Rust와 Cargo, Node.js와 npm을 설치합니다. 저장소 루트에서 다음 명령을 실행합니다.

```sh
make dev
```

npm 의존성을 설치하고 Tauri 앱을 실행합니다. 릴리스 앱을 빌드해 `/Applications`에 설치하려면 `make install`을 실행한 뒤 `make run`으로 앱을 엽니다.

## 포트 포워딩 시작하기

SSH 호스트에서 접근할 수 있는 PostgreSQL 서버가 `db.internal:5432`에 있다고 가정합니다.

1. `ssh -o BatchMode=yes bastion`으로 추가 입력 없이 접속되는지 확인합니다. `bastion`은 본인의 SSH 별칭으로 바꿉니다. 키에 암호가 걸려 있다면 먼저 SSH 에이전트에 키를 등록합니다.
2. **프로필 → 새 프로필**에서 이름을 입력하고 `~/.ssh/config`에 등록한 별칭을 선택합니다. 사용자, 포트, 키 파일, 경유 호스트가 자동으로 채워집니다.
3. **포워드 추가**를 누릅니다. 수신 포트에 `15432`, 목적지 호스트에 `db.internal`, 목적지 포트에 `5432`를 입력하고 **저장**을 누릅니다.
4. **상태**에서 프로필을 선택하고 **연결**을 누릅니다. 데이터베이스 클라이언트에서 `127.0.0.1:15432`로 접속합니다.

## 사설망 대역에 접속하기

여러 서비스에 사설 IP 주소로 접속하려면 `10.20.0.0/16` 같은 대역을 추가하고 켭니다. 터널을 거치지 않고 직접 접속할 하위 대역은 제외 대역에 등록합니다.

내부 도메인을 사용하려면 DNS 서버와 해당 서버에서 조회할 도메인을 지정합니다. 조회 결과로 받은 IP 주소가 켜진 대역에 속하고 제외 대역에 포함되지 않아야 터널을 통해 접속합니다.

대역이나 DNS를 설정한 프로필을 연결하면 앱이 네트워크 헬퍼를 `/Library/PrivilegedHelperTools`에 설치하고 LaunchDaemon으로 등록합니다. macOS는 헬퍼를 설치·업데이트·제거할 때만 관리자 암호를 묻고, 평소 연결에는 묻지 않습니다.

앱을 업데이트하거나 다시 설치하지 않았는데 헬퍼를 교체하는 암호 창이 뜨면 취소합니다.

헬퍼만 제거하려면 **설정**의 **네트워크 헬퍼**에서 **제거**를 누릅니다.

앱과 헬퍼를 함께 제거하려면 설치 방법에 맞는 명령을 실행합니다.

- Homebrew로 설치했다면 `brew uninstall --cask x-mesh/tap/ssh-jumper`를 실행합니다.
- 소스에서 설치했다면 `make uninstall`을 실행합니다.

앱만 휴지통에 버리면 헬퍼가 남습니다.

헬퍼가 설치되어 있으면 `brew upgrade`가 헬퍼를 지우며 터미널에서 암호를 묻습니다. 앱은 다음에 대역이나 DNS 프로필을 연결할 때 헬퍼를 다시 설치합니다.

## 개발 명령어

| 명령어 | 용도 |
| --- | --- |
| `make build` | 헬퍼를 포함한 `target/release/bundle/macos/ssh-jumper.app` 빌드 |
| `make package` | 앱을 빌드해 `target/package/ssh-jumper-macos-<버전>-<아키텍처>.zip`으로 묶기 |
| `make test` | Rust 워크스페이스 테스트 실행 |
| `make check` | 테스트, Clippy, 프런트엔드 빌드, UI 검사 실행 (`jstyle` CLI 필요) |

## 릴리스

`make bump VERSION=0.2.0`으로 `package.json`, `src-tauri/tauri.conf.json`, 모든 `Cargo.toml`, lock 파일 두 개의 버전을 함께 바꿉니다. `make version`은 버전이 모두 같은지 확인합니다. `v0.2.0` 같은 태그를 푸시하면 `.github/workflows/release.yml`이 arm64와 x86_64 zip을 빌드하고, GitHub 릴리스를 만들고, [x-mesh/homebrew-tap](https://github.com/x-mesh/homebrew-tap)에 `Casks/ssh-jumper.rb`를 씁니다. tap 갱신에는 `HOMEBREW_TAP_GITHUB_TOKEN` 시크릿이 필요합니다.

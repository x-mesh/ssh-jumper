APP_NAME    := ssh-jumper
APP_BUNDLE  := target/release/bundle/macos/$(APP_NAME).app
INSTALL_DIR ?= /Applications

# sudo로 지우는 대상이라 명령줄이나 환경 변수로 바꾸지 못하게 한다.
override HELPER_LABEL := com.sshjumper.helper
override HELPER_BIN := /Library/PrivilegedHelperTools/com.sshjumper.helper
override HELPER_PLIST := /Library/LaunchDaemons/com.sshjumper.helper.plist
override HELPER_SOCK := /var/run/com.sshjumper.helper.sock
override HELPER_LOG := /var/log/com.sshjumper.helper.log

.DEFAULT_GOAL := help
.PHONY: help deps dev build build-debug package version bump install uninstall run test lint check clean

help: ## 이 목록 보기
	@awk 'BEGIN {FS = ":.*## "} /^[a-z-]+:.*## / {printf "  make %-12s %s\n", $$1, $$2}' $(MAKEFILE_LIST)

node_modules: package.json package-lock.json
	npm ci
	@touch node_modules

deps: node_modules ## npm 의존성 설치

dev: node_modules ## 개발 실행 (디버그 빌드, 코드 바꾸면 다시 빌드)
	npm run tauri dev

build: node_modules ## 릴리스 .app 빌드 (헬퍼 포함, 미서명)
	npm run tauri build -- --bundles app
	@echo "빌드 결과: $(APP_BUNDLE)"

package: node_modules ## 릴리스 .app을 아키텍처별 zip으로 묶기 (target/package/, brew 배포용)
	scripts/package-app.sh

version: ## 모든 매니페스트의 버전이 같은지 확인하고 출력
	@scripts/version.sh

bump: ## 모든 매니페스트와 lock 파일의 버전 올리기 (make bump VERSION=X.Y.Z)
	@test -n "$(VERSION)" || { echo "사용법: make bump VERSION=X.Y.Z"; exit 2; }
	scripts/bump-version.sh $(VERSION)

build-debug: node_modules ## 디버그 .app 빌드
	npm run tauri build -- --debug --bundles app
	@echo "빌드 결과: target/debug/bundle/macos/$(APP_NAME).app"

install: build ## 릴리스 .app을 /Applications에 설치 (INSTALL_DIR로 변경 가능, 실행 중이면 먼저 종료)
	@if pgrep -x $(APP_NAME) >/dev/null; then \
		echo "실행 중인 $(APP_NAME)을 종료합니다."; \
		osascript -e 'quit app "$(APP_NAME)"' || true; \
		sleep 2; \
	fi
	rm -rf "$(INSTALL_DIR)/$(APP_NAME).app"
	ditto "$(APP_BUNDLE)" "$(INSTALL_DIR)/$(APP_NAME).app"
	@echo "설치 완료: $(INSTALL_DIR)/$(APP_NAME).app"

uninstall: ## 설치한 앱과 root 소유 헬퍼 삭제 (헬퍼가 있으면 sudo 암호를 묻습니다)
	@if pgrep -x $(APP_NAME) >/dev/null; then \
		echo "실행 중인 $(APP_NAME)을 종료합니다."; \
		osascript -e 'quit app "$(APP_NAME)"' || true; \
		sleep 2; \
	fi
	@if [ -e "$(HELPER_PLIST)" ] || [ -e "$(HELPER_BIN)" ] || launchctl print system/$(HELPER_LABEL) >/dev/null 2>&1; then \
		echo "root 헬퍼를 삭제합니다. sudo 암호를 묻습니다."; \
		sudo launchctl bootout system/$(HELPER_LABEL) || true; \
		sudo rm -f "$(HELPER_BIN)" "$(HELPER_PLIST)" "$(HELPER_SOCK)" "$(HELPER_LOG)" || exit 1; \
		n=0; \
		while launchctl print system/$(HELPER_LABEL) >/dev/null 2>&1; do \
			if [ "$$n" -ge 50 ]; then echo "오류: 헬퍼 job이 아직 로드되어 있습니다: system/$(HELPER_LABEL)" >&2; exit 1; fi; \
			sleep 0.2; n=$$((n+1)); \
		done; \
	fi
	rm -rf "$(INSTALL_DIR)/$(APP_NAME).app"

run: ## 설치한 앱 실행
	open "$(INSTALL_DIR)/$(APP_NAME).app"

test: ## Rust 테스트
	cargo test --workspace

lint: node_modules ## clippy, 타입 검사·프런트 빌드, 키트 검사
	cargo clippy --workspace --all-targets -- -D warnings
	npm run build
	npm run check:ui

check: test lint ## 테스트와 lint 모두

clean: ## 빌드 결과 삭제
	cargo clean
	rm -rf dist src-tauri/binaries

APP_NAME    := ssh-jumper
APP_BUNDLE  := target/release/bundle/macos/$(APP_NAME).app
INSTALL_DIR ?= /Applications

.DEFAULT_GOAL := help
.PHONY: help deps dev build build-debug install uninstall run test lint check clean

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

uninstall: ## 설치한 앱 삭제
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

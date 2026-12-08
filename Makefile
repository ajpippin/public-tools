CARGO ?= cargo
# Every crate, and the libraries among them: build, lint, test, coverage and
# clean cover every crate; install and cross only the tools.
CRATES := $(sort $(patsubst %/Cargo.toml,%,$(wildcard */Cargo.toml)))
LIBRARIES := common
TOOLS := $(filter-out $(LIBRARIES),$(CRATES))
SELECTED_CRATES := $(if $(strip $(TOOL)),$(TOOL),$(CRATES))
SELECTED_TOOLS := $(if $(strip $(TOOL)),$(TOOL),$(TOOLS))
COVERAGE_DIR ?= coverage
DOCKER ?= docker
DIST_DIR ?= dist
BUILDER ?= multiplatform

.DEFAULT_GOAL := build

.PHONY: all build install lint test coverage check cross clean list help validate validate-tools

all: build

help:
	@echo "Usage: make [build|install|lint|test|coverage|check|cross|clean|list] [TOOL=name]"
	@echo
	@echo "Without TOOL, targets operate on every discovered Rust tool, and all but"
	@echo "install and cross on the shared libraries ($(LIBRARIES)) too."
	@echo "coverage writes one LCOV report per tool to $(COVERAGE_DIR)/<tool>.lcov."
	@echo "cross builds Linux amd64, Linux arm64 and macOS universal binaries in"
	@echo "Docker, to $(DIST_DIR)/<tool>/<tool>-<platform>."

list:
	@for tool in $(TOOLS); do echo "$$tool"; done

validate:
	@set -eu; \
	for tool in $(SELECTED_CRATES); do \
		test -f "$$tool/Cargo.toml" || { echo "unknown Rust tool: $$tool" >&2; exit 1; }; \
	done

# install and cross make binaries, which a library doesn't have.
validate-tools: validate
	@set -eu; \
	for tool in $(SELECTED_TOOLS); do \
		case " $(LIBRARIES) " in *" $$tool "*) echo "$$tool is a library, not a tool" >&2; exit 1;; esac; \
	done

build: validate
	@set -eu; \
	for tool in $(SELECTED_CRATES); do \
		echo "build  $$tool"; \
		$(CARGO) build --release --manifest-path "$$tool/Cargo.toml"; \
	done

install: validate-tools
	@set -eu; \
	for tool in $(SELECTED_TOOLS); do \
		echo "install $$tool"; \
		$(MAKE) -C "$$tool" -f .makefile install; \
	done

lint: validate
	@set -eu; \
	for tool in $(SELECTED_CRATES); do \
		echo "lint   $$tool"; \
		$(CARGO) fmt --check --manifest-path "$$tool/Cargo.toml"; \
		$(CARGO) clippy --all-targets --manifest-path "$$tool/Cargo.toml" -- -D warnings; \
	done

test: validate
	@set -eu; \
	for tool in $(SELECTED_CRATES); do \
		echo "test   $$tool"; \
		$(CARGO) test --manifest-path "$$tool/Cargo.toml"; \
	done

check: lint test

# Runs each tool's tests under instrumentation (replaces `test`). Source paths
# are made relative to the repository root so SonarQube can resolve them.
coverage: validate
	@set -eu; \
	mkdir -p "$(COVERAGE_DIR)"; \
	for tool in $(SELECTED_CRATES); do \
		echo "cover  $$tool"; \
		$(CARGO) llvm-cov --manifest-path "$$tool/Cargo.toml" --lcov --output-path "$(COVERAGE_DIR)/$$tool.lcov"; \
		sed -i.bak "s|^SF:$(CURDIR)/|SF:|" "$(COVERAGE_DIR)/$$tool.lcov"; \
		rm -f "$(COVERAGE_DIR)/$$tool.lcov.bak"; \
		$(CARGO) llvm-cov report --manifest-path "$$tool/Cargo.toml" --summary-only; \
	done

# Builds each tool for Linux amd64, Linux arm64 and macOS (universal) with
# Docker buildx and cross.Dockerfile, into $(DIST_DIR)/<tool>/. Creates the
# $(BUILDER) builder the first time.
cross: validate-tools
	@set -eu; \
	$(DOCKER) buildx inspect "$(BUILDER)" >/dev/null 2>&1 || \
		$(DOCKER) buildx create --name "$(BUILDER)" --driver docker-container \
			--platform linux/arm64,linux/amd64 --bootstrap; \
	for tool in $(SELECTED_TOOLS); do \
		echo "cross  $$tool"; \
		rm -rf "$(DIST_DIR)/$$tool"; \
		$(DOCKER) buildx build --builder "$(BUILDER)" --file cross.Dockerfile \
			--build-arg TOOL="$$tool" \
			--output "type=local,dest=$(DIST_DIR)/$$tool" .; \
	done

clean: validate
	@set -eu; \
	for tool in $(SELECTED_CRATES); do \
		echo "clean  $$tool"; \
		$(CARGO) clean --manifest-path "$$tool/Cargo.toml"; \
	done; \
	rm -rf "$(COVERAGE_DIR)" "$(DIST_DIR)"

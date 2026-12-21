PYTHON ?= python3
BINDIR ?= $(HOME)/.local/bin

.DEFAULT_GOAL := build

.PHONY: all build install test clean

all: build

# A script has nothing to compile, so this only checks its syntax.
build:
	$(PYTHON) -c 'import ast; ast.parse(open("scon", encoding="utf-8").read(), "scon")'

# The installed copy is outside the repository, so it gets its version here.
install: build
	install -d "$(BINDIR)"
	@set -eu; \
	version=$$($(PYTHON) scon --version); \
	script=$$(mktemp); \
	trap 'rm -f "$$script"' EXIT; \
	sed "s|^VERSION = .*|VERSION = \"$${version#scon }\"|" scon > "$$script"; \
	echo "install $$version in $(BINDIR)"; \
	install -m 0755 "$$script" "$(BINDIR)/scon"

test:
	$(PYTHON) -B -m unittest discover -s tests

clean:
	rm -rf tests/__pycache__

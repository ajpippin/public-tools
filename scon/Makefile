PYTHON ?= python3
BINDIR ?= $(HOME)/.local/bin

.DEFAULT_GOAL := build

.PHONY: all build install test clean

all: build

# A script has nothing to compile, so this only checks its syntax.
build:
	$(PYTHON) -c 'import ast; ast.parse(open("scon", encoding="utf-8").read(), "scon")'

install: build
	install -d "$(BINDIR)"
	install -m 0755 scon "$(BINDIR)/scon"

test:
	$(PYTHON) -B -m unittest discover -s tests

clean:
	rm -rf tests/__pycache__

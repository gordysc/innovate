# Everyday commands for Innovate. Run `make` to list them, or `make app/help` for one section.

APP_ID := dev.innovate.Innovate
TARGET := $(or $(CARGO_TARGET_DIR),target)
SYSTEM := $(shell uname -s)

# Where app/install puts the app on Linux: make app/install PREFIX=/opt/innovate
PREFIX ?= $(HOME)/.local
# Where app/install puts the app on macOS
APPLICATIONS ?= $(HOME)/Applications

# What app/snap draws: make app/snap SCENE=containers THEME=light SIZE=860x520
SCENE ?= overview
THEME ?= dark
SIZE ?= 1280x800
SNAP ?= $(TARGET)/snaps/$(SCENE)-$(THEME)-$(SIZE).png

# What package/build makes: make package/build FORMATS=deb,appimage,tar-gz
ifeq ($(SYSTEM),Darwin)
FORMATS ?= dmg,app-zip
else
FORMATS ?= deb,tar-gz
endif

# Rune's bundler, kept in this repo's build folder. It has to match the revision the app is built with.
RUNE := $(TARGET)/tools/bin/rune
RUNE_REV = $(shell sed -n 's/^rune = .*rev = "\([0-9a-f]*\)".*/\1/p' Cargo.toml)

# $(call section,<ansi color code>,<title>): print a colored section header with dividers
define section
	@printf '\n\033[1;$(1)m%s\033[0m\n' '────────────────────────────────────────────────────'
	@printf '\033[1;$(1)m $(2)\033[0m\n'
	@printf '\033[1;$(1)m%s\033[0m\n' '────────────────────────────────────────────────────'
endef

# $(call print_targets,<prefix>): print the ## comment lines whose target matches the prefix, target names in cyan
define print_targets
	@sed -n 's/^## //p' $(MAKEFILE_LIST) | grep '^$(1)' | awk -F': ' '{ printf "  \033[36m%-18s\033[0m %s\n", $$1, $$2 }'
endef

# ==================================================================================== #
# HELPERS
# ==================================================================================== #

## help: show this help message
.PHONY: help
help:
	$(call section,33,📖 HELP)
	$(call print_targets,help)
	$(call section,35,🚀 APP)
	$(call print_targets,app/)
	$(call section,32,✅ CHECK)
	$(call print_targets,check/)
	$(call section,36,📦 PACKAGE)
	$(call print_targets,package/)
	$(call section,34,📚 DOCS)
	$(call print_targets,docs/)

.PHONY: app/help check/help package/help docs/help
app/help check/help package/help docs/help: %/help:
	@echo 'Usage:'
	$(call print_targets,$*/)

.DEFAULT_GOAL := help

# ==================================================================================== #
# APP
# ==================================================================================== #

## app/help: show the help for the app section

## app/run: build the app and run it, with nothing to install
.PHONY: app/run
app/run: app/build
	$(TARGET)/release/innovate

## app/demo: build the app and run it with made-up data (no Docker or .NET needed)
.PHONY: app/demo
app/demo: app/build
	$(TARGET)/release/innovate --demo

## app/dev: run a debug build with its logs on (quicker to rebuild, slower to run)
.PHONY: app/dev
app/dev:
	INNOVATE_LOG="$${INNOVATE_LOG:-info,innovate=debug}" cargo run --locked -p innovate

## app/build: build the app into target/release/innovate
.PHONY: app/build
app/build:
	cargo build --release --locked -p innovate

## app/install: build the app and add it to your app launcher, without an installer (PREFIX=~/.local)
.PHONY: app/install
ifeq ($(SYSTEM),Darwin)
app/install: package/tools
	$(RUNE) bundle -p innovate --format app --out-dir dist
	mkdir -p "$(APPLICATIONS)"
	ditto dist/Innovate.app "$(APPLICATIONS)/Innovate.app"
	@echo 'Installed $(APPLICATIONS)/Innovate.app. Delete it to uninstall.'
else
app/install: app/build
	install -Dm755 $(TARGET)/release/innovate "$(PREFIX)/bin/innovate"
	install -Dm644 assets/icon.svg "$(PREFIX)/share/icons/hicolor/scalable/apps/$(APP_ID).svg"
	install -Dm644 assets/$(APP_ID).desktop "$(PREFIX)/share/applications/$(APP_ID).desktop"
	sed -i 's|^Exec=.*|Exec="$(PREFIX)/bin/innovate"|' "$(PREFIX)/share/applications/$(APP_ID).desktop"
	@echo 'Installed these files. Delete them to uninstall:'
	@echo '  $(PREFIX)/bin/innovate'
	@echo '  $(PREFIX)/share/icons/hicolor/scalable/apps/$(APP_ID).svg'
	@echo '  $(PREFIX)/share/applications/$(APP_ID).desktop'
endif

## app/snap: draw a page to a PNG without opening a window (SCENE=containers THEME=light SIZE=860x520)
.PHONY: app/snap
app/snap:
	@mkdir -p "$(dir $(SNAP))"
	cargo run --locked -p innovate -- --snap "$(SNAP)" --scene $(SCENE) --theme $(THEME) --size $(SIZE) --settle

## app/clean: delete the build folder
.PHONY: app/clean
app/clean:
	cargo clean

# ==================================================================================== #
# CHECK
# ==================================================================================== #

## check/help: show the help for the check section

## check/all: run every check CI runs on the code, worth doing before you push
.PHONY: check/all
check/all: check/format check/lint check/test

## check/format: check the formatting
.PHONY: check/format
check/format:
	cargo fmt --all --check

## check/lint: run clippy, with warnings as errors
.PHONY: check/lint
check/lint:
	cargo clippy --workspace --all-targets --locked -- -D warnings

## check/test: run the tests
.PHONY: check/test
check/test:
	cargo test --workspace --locked

## check/live: run the tests that need Docker, .NET 11 and the Aspire CLI
.PHONY: check/live
check/live:
	cargo test --workspace --locked -- --ignored

## check/fix: apply clippy's suggestions and format the code
.PHONY: check/fix
check/fix:
	cargo clippy --workspace --all-targets --fix --allow-dirty --allow-staged
	cargo fmt --all

# ==================================================================================== #
# PACKAGE
# ==================================================================================== #

## package/help: show the help for the package section

## package/build: build installers for this system into dist (FORMATS=deb,tar-gz)
.PHONY: package/build
package/build: package/tools
	$(RUNE) bundle -p innovate --format $(FORMATS) --out-dir dist

## package/tools: build Rune's bundler into target/tools (package/build does this for you)
.PHONY: package/tools
package/tools:
	cargo install --git https://github.com/anomalyco/rune --rev $(RUNE_REV) --locked --root $(TARGET)/tools rune-cli

# ==================================================================================== #
# DOCS
# ==================================================================================== #

## docs/help: show the help for the docs section

## docs/dev: serve the docs site locally, reloading as you edit
.PHONY: docs/dev
docs/dev: docs/install
	npm --prefix docs run dev

## docs/build: build the docs site, failing on dead links
.PHONY: docs/build
docs/build: docs/install
	npm --prefix docs run build

## docs/install: install what the docs site is built with
.PHONY: docs/install
docs/install:
	npm --prefix docs ci

## docs/screenshots: retake the docs site's screenshots from the demo
.PHONY: docs/screenshots
docs/screenshots:
	cargo build --locked -p innovate
	./docs/scripts/screenshots.sh $(TARGET)/debug/innovate

SHELL := /usr/bin/env
.ONESHELL:
.SHELLFLAGS := bash -euo pipefail -c

include source.mk

ROOT := $(abspath .)
DOWNLOAD_DIR ?= $(ROOT)/downloads
SOURCE_DIR ?= $(ROOT)/source
ARCHIVE := $(DOWNLOAD_DIR)/$(FIREFOX_SOURCE)

.PHONY: fetch verify source extract-source patch check-patches prepare build smoke clean

fetch:
	mkdir -p '$(DOWNLOAD_DIR)'
	if [[ -f '$(ARCHIVE)' ]]; then
		if $(MAKE) verify; then exit 0; fi
		echo 'Cached Firefox archive failed verification; downloading it again' >&2
		rm -f -- '$(ARCHIVE)'
	fi
	trap 'rm -f -- "$(ARCHIVE).part"' EXIT
	curl --fail --location --retry 3 --output '$(ARCHIVE).part' '$(FIREFOX_URL)'
	printf '%s  %s\n' '$(FIREFOX_SHA512)' '$(ARCHIVE).part' | sha512sum -c -
	mv -- '$(ARCHIVE).part' '$(ARCHIVE)'

verify:
	printf '%s  %s\n' '$(FIREFOX_SHA512)' '$(ARCHIVE)' | sha512sum -c -

source: fetch
	$(MAKE) extract-source

# Internal target: callers must finish fetch (including verification) first.
extract-source:
	rm -rf -- '$(SOURCE_DIR)'
	mkdir -p '$(SOURCE_DIR)'
	tar -xJf '$(ARCHIVE)' -C '$(SOURCE_DIR)' --strip-components=1
	cp '$(ROOT)/mozconfig' '$(SOURCE_DIR)/mozconfig'
	git -C '$(SOURCE_DIR)' init -q
	git -C '$(SOURCE_DIR)' config user.name 'AgentFox Engine'
	git -C '$(SOURCE_DIR)' config user.email 'engine@agentfox.invalid'
	git -C '$(SOURCE_DIR)' config commit.gpgsign false
	git -C '$(SOURCE_DIR)' config core.autocrlf false
	# The baseline is the archive's tree on every system. Ignore rules match by exact case
	# (git turns core.ignorecase on for a case-insensitive disk, as on macOS and Windows,
	# and three tracked files then match an ignore rule), and the executable bits are the
	# archive's, not what this disk records (Windows records none).
	git -C '$(SOURCE_DIR)' -c core.ignorecase=false add -A
	export LC_ALL=C
	executable=$$(mktemp) indexed=$$(mktemp)
	trap 'rm -f -- "$$executable" "$$indexed"' EXIT
	tar -tvJf '$(ARCHIVE)' |
		awk '/^-..x/ { sub(/^[^ ]+ +[^ ]+ +[^ ]+ +[^ ]+ +[^ ]+ +[^\/]*\//, ""); print }' |
		sort > "$$executable"
	git -C '$(SOURCE_DIR)' -c core.quotepath=off ls-files -s |
		awk -F '\t' '$$1 ~ /^100755 / { print $$2 }' | sort > "$$indexed"
	comm -23 "$$executable" "$$indexed" | git -C '$(SOURCE_DIR)' update-index --chmod=+x --stdin
	comm -13 "$$executable" "$$indexed" | git -C '$(SOURCE_DIR)' update-index --chmod=-x --stdin
	git -C '$(SOURCE_DIR)' commit -q -m 'baseline: Mozilla Firefox $(FIREFOX_VERSION)'

patch:
	'$(ROOT)/scripts/apply-patches.sh' '$(SOURCE_DIR)'

check-patches:
	'$(ROOT)/scripts/apply-patches.sh' '$(SOURCE_DIR)' --check

prepare: fetch
	# A same-version Git baseline lets us reject a bad patch series before
	# extracting anything. A fresh source pin needs a new baseline instead.
	if [[ -d '$(SOURCE_DIR)/.git' ]] && \
		cmp -s '$(SOURCE_DIR)/browser/config/version.txt' <(printf '%s\n' '$(FIREFOX_VERSION)'); then
		$(MAKE) check-patches
	fi
	parent=$$(dirname -- '$(SOURCE_DIR)')
	mkdir -p -- "$$parent"
	candidate=$$(mktemp -d "$$parent/.agentfox-prepare.XXXXXX")
	trap 'rm -rf -- "$$candidate"' EXIT
	$(MAKE) SOURCE_DIR="$$candidate/source" extract-source
	$(MAKE) SOURCE_DIR="$$candidate/source" patch
	# Only the verified, fully patched candidate can replace the old tree.
	rm -rf -- '$(SOURCE_DIR)'
	mv -T -- "$$candidate/source" '$(SOURCE_DIR)'

build:
	'$(ROOT)/scripts/build.sh' build

smoke:
	'$(ROOT)/scripts/build.sh' smoke

clean:
	rm -rf '$(SOURCE_DIR)'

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
	export LC_ALL=C
	scratch=$$(mktemp -d)
	trap 'rm -rf -- "$$scratch"' EXIT
	# The archive's regular files as "mode member" (GNU tar's listing: mode, owner, size,
	# date, time, member), and their paths below the archive's top directory.
	tar -tvJf '$(ARCHIVE)' |
		awk '/^-/ { mode = $$1; sub(/^[^ ]+ +[^ ]+ +[^ ]+ +[^ ]+ +[^ ]+ +/, ""); print mode " " $$0 }' \
		> "$$scratch/listing"
	cut -d ' ' -f 2- "$$scratch/listing" | sed 's|^[^/]*/||' | sort > "$$scratch/files"
	tar -xJf '$(ARCHIVE)' -C '$(SOURCE_DIR)' --strip-components=1
	# MSYS2 takes "name" for "name.exe" when only one exists, so extracting "baz" after
	# "baz.exe" (testing/mozbase/mozfile/tests/files/which) deletes baz.exe. What the first
	# pass lost comes out again on its own, and then every file must be there.
	present() { (cd '$(SOURCE_DIR)' && find . -type f) | sed 's|^\./||' | sort; }
	present > "$$scratch/present"
	comm -23 "$$scratch/files" "$$scratch/present" > "$$scratch/missing"
	if [[ -s $$scratch/missing ]]; then
		echo "extracting again: $$(wc -l < "$$scratch/missing") file(s) the first pass lost"
		awk 'NR == FNR { lost[$$0] = 1; next }
			{ member = substr($$0, index($$0, " ") + 1); path = member
			  sub(/^[^\/]*\//, "", path); if (path in lost) print member }' \
			"$$scratch/missing" "$$scratch/listing" |
			tar -xJf '$(ARCHIVE)' -C '$(SOURCE_DIR)' --strip-components=1 -T -
		present > "$$scratch/present"
		if comm -23 "$$scratch/files" "$$scratch/present" | grep .; then
			echo 'the files above are still missing after extracting them again' >&2
			exit 1
		fi
	fi
	cp '$(ROOT)/mozconfig' '$(SOURCE_DIR)/mozconfig'
	git -C '$(SOURCE_DIR)' init -q
	git -C '$(SOURCE_DIR)' config user.name 'AgentFox Engine'
	git -C '$(SOURCE_DIR)' config user.email 'engine@agentfox.invalid'
	git -C '$(SOURCE_DIR)' config commit.gpgsign false
	git -C '$(SOURCE_DIR)' config core.autocrlf false
	# No background gc or maintenance after the baseline commit: on Windows its open files
	# keep prepare from moving the finished tree into place.
	git -C '$(SOURCE_DIR)' config gc.auto 0
	git -C '$(SOURCE_DIR)' config maintenance.auto false
	# The baseline is the archive's tree on every system. Ignore rules match by exact case
	# (git turns core.ignorecase on for a case-insensitive disk, as on macOS and Windows,
	# and three tracked files then match an ignore rule), and the executable bits are the
	# archive's, not what this disk records (Windows records none).
	git -C '$(SOURCE_DIR)' -c core.ignorecase=false add -A
	awk '$$1 ~ /^-..x/ { sub(/^[^ ]+ [^\/]*\//, ""); print }' "$$scratch/listing" |
		sort > "$$scratch/executable"
	git -C '$(SOURCE_DIR)' -c core.quotepath=off ls-files -s |
		awk -F '\t' '$$1 ~ /^100755 / { print $$2 }' | sort > "$$scratch/indexed"
	comm -23 "$$scratch/executable" "$$scratch/indexed" |
		git -C '$(SOURCE_DIR)' update-index --chmod=+x --stdin
	comm -13 "$$scratch/executable" "$$scratch/indexed" |
		git -C '$(SOURCE_DIR)' update-index --chmod=-x --stdin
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
	# Windows refuses to rename a folder while a scanner still holds a file in it.
	for attempt in 1 2 3 4 5 6; do
		if mv -T -- "$$candidate/source" '$(SOURCE_DIR)'; then break; fi
		if ((attempt == 6)); then ps -W 2>/dev/null | grep -i 'git\|tar' || true; exit 1; fi
		echo "moving the prepared source failed; trying again in 20 s"
		sleep 20
	done

build:
	'$(ROOT)/scripts/build.sh' build

smoke:
	'$(ROOT)/scripts/build.sh' smoke

clean:
	rm -rf '$(SOURCE_DIR)'
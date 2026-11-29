# The build entry points. The /deslag-build-doctrine skill governs this file:
# target names are a verb then a scope, the bare verb does everything, help
# lists build, test, check, clean in that order, and set targets come first.

.DEFAULT_GOAL := help

SCRIPTS := scripts
BLOBSTORE := $(SCRIPTS)/blobstore
CRATES := $(SCRIPTS)/crates
EWT := $(SCRIPTS)/ewt
HARPER := $(SCRIPTS)/harper
SPACY := $(SCRIPTS)/spacy
TRAIN := $(SCRIPTS)/train
LABEL := $(SCRIPTS)/label

# The tools the generate-label-* targets run, built with the release profile.
LABEL_BIN := $(or $(CARGO_TARGET_DIR),target)/release
GOLD_BIN := $(LABEL_BIN)/deslag-gold
EXAM_BIN := $(LABEL_BIN)/deslag-exam

# The cap on what labelling may spend, in dollars, counted over the whole ledger, which lives in a state
# directory shared by every checkout: $LABEL_STATE, or ${XDG_STATE_HOME:-$HOME/.local/state}/deslag-label,
# so a new worktree starts with the spend of the others (the first time, it imports .label/ledger.tsv);
# LABEL_FLAGS go to label.py, to the step a target runs, and in generate-label-cost to its judge step, so
# `--strict` and `--settle-from NAME` work there; LABEL_TAG_FLAGS are the flags of that target's tag step;
# LABEL_INTO is the directory under .label/<set> that judge writes and the report reads;
# LABEL_REPORT_FLAGS go to the report, such as `--versus merge`.
MAX_USD ?= 8
LABEL_FLAGS ?=
# `--limit N` in LABEL_FLAGS belongs to a tag step, which is the one that takes it: generate-label-cost
# sends it there, and the rest of LABEL_FLAGS to its judge step.
LABEL_FLAGS_JOINED = $(subst --limit ,--limit=,$(LABEL_FLAGS))
LABEL_LIMIT = $(subst =, ,$(filter --limit=%,$(LABEL_FLAGS_JOINED)))
LABEL_JUDGE_FLAGS = $(filter-out --limit=%,$(LABEL_FLAGS_JOINED))
LABEL_TAG_FLAGS ?=
LABEL_INTO ?= merge
LABEL_REPORT_FLAGS ?=

# The silver set's run (scripts/label/README.md, Silver). SILVER_DIR holds the draw's parts, part-01 to
# part-NN; SILVER_PREFIX, SILVER_PARTS, SILVER_MIX and SILVER_DRAW_FLAGS are the draw
# (generate-silver-draw); SILVER_MERGE is the merge directory inside each part that `finish --trains yes`
# wrote; SILVER_NAME, as YYYY-MM-DD-slug, names the batch, whose draft, which the audit is drawn from, goes
# in SILVER_DRAFT_DIR/SILVER_NAME and whose audited build in SILVER_BATCH_DIR/SILVER_NAME, since a batch is
# never written over another; SILVER_ANNOTATIONS_LICENSE is the licence the labels are published under, MIT
# by the owner's choice; SILVER_BUILD_FLAGS reach `silver build`, such as --audit, --archive-sha256 and --noise.
SILVER_DIR ?= .label/silver
SILVER_PREFIX ?= sa
SILVER_PARTS ?= 10
SILVER_MIX ?= 1175,725,390,280,950,615,310,245,45,35,15,15
SILVER_DRAW_FLAGS ?= --per-file 3 --per-repo 12
SILVER_MERGE ?= merge-spacy
SILVER_NAME ?=
SILVER_DRAFT_DIR ?= $(SILVER_DIR)/draft
SILVER_BATCH_DIR ?= $(SILVER_DIR)/batch
# Where generate-silver-assemble writes: the draft the audit is drawn from, or with --audit the batch, so
# that the audited build does not meet the draft's directory.
SILVER_OUT = $(if $(findstring --audit,$(SILVER_BUILD_FLAGS)),$(SILVER_BATCH_DIR),$(SILVER_DRAFT_DIR))
SILVER_ANNOTATIONS_LICENSE ?= MIT
SILVER_BUILD_FLAGS ?=
# The part generate-silver-part labels, as two digits.
PART ?=
# The parts of the draw there are, in order; expanded when a recipe uses it, after the draw.
SILVER_PART_DIRS = $(patsubst %/manifest.tsv,%,$(sort $(wildcard $(SILVER_DIR)/part-*/manifest.tsv)))

# The treebank's dev file, in the release ewt.lock pins.
EWT_DEV := .ewt/$(shell awk '$$1 == "release" { print $$2 }' $(EWT)/ewt.lock)/en_ewt-ud-dev.conllu

# Flags for every cargo call. `ci` and `ci-fast` add --locked so a stale
# Cargo.lock fails there instead of being rewritten.
CARGO_FLAGS ?=

# The sweep under tools/sweep is outside the workspace, with a manifest and a lock of its own, so each
# gate that covers the workspace takes a second cargo line for it. It builds into the same target
# directory, so the CI cache of target/ holds its build too. Pass it CARGO_FLAGS and never a profile
# of the workspace, such as --profile fast, which it lacks.
SWEEP := --manifest-path tools/sweep/Cargo.toml
SWEEP_TARGET := --target-dir $(or $(CARGO_TARGET_DIR),target)
# The Python that test-python and generate-weights need, as the python workflow pins it: the weights'
# digit ranges are cut from its Unicode tables.
PYTHON_VERSION := 3.13

.PHONY: help \
        build build-batches build-release \
        test test-blobs test-brill test-brill-deslag test-brill-percept test-confinement test-ewt \
        test-exam test-fast test-label test-owner test-percept test-product test-python test-scanners \
        test-shapes test-shapes-milestone test-silver \
        test-spacy \
        test-ticlist-brill-deslag test-ticlist-brill-percept test-ticlist-percept test-tier test-time \
        test-tools \
        check check-clippy check-deslag check-doc check-fmt check-msrv check-publish check-release \
        check-typos \
        clean clean-blobs clean-crates clean-ewt clean-harper clean-label clean-spacy clean-train \
        ci ci-fast \
        fix fix-catalog fix-clippy fix-fmt fix-golden fix-test-output \
        preflight preflight-python install \
        fetch-blobs fetch-crates fetch-ewt fetch-harper fetch-spacy generate-brill generate-brill-deslag \
        generate-brill-percept generate-label-audit generate-label-cost generate-label-dev \
        generate-label-judge-dev generate-label-judge-owner generate-label-owner \
        generate-label-report-dev generate-label-report-owner generate-label-spacy \
        generate-percept generate-shapes generate-weights generate-silver-assemble generate-silver-draw generate-silver-part \
        generate-spacy publish-blobs build-label

help:
	@echo "build            build deslag and the crates under tools/ with the debug profile"
	@echo "build-batches    build the batches in $(BLOBSTORE)/batches/ the big tier lacks; network, so not in build"
	@echo "build-release    build with the release profile"
	@echo "test             test-exam, test-product and test-tools: every Rust test that needs no network,"
	@echo "                 doctests included, the exam's gates and the owner set's metrics; not test-python,"
	@echo "                 which the python workflow runs on every pull request"
	@echo "test-blobs       fetch the corpus's big tier, then test-silver, test-tier and test-time; needs the"
	@echo "                 network, so not in test"
	@echo "test-brill       train the Brill tagger on the treebank's train set, grade it on the dev and owner sets with"
	@echo "                 deslag-exam and compare it with deslag, its initial tagger and the perceptron;"
	@echo "                 generates first, so minutes, not in test or ci; run test-percept first for the"
	@echo "                 perceptron's comparison"
	@echo "test-brill-deslag"
	@echo "                 train the Brill tagger that starts from deslag's own readings, grade it on the"
	@echo "                 dev and owner sets with deslag-exam, judge it against the dev gates and compare it"
	@echo "                 with deslag, the perceptron and the first Brill tagger; generates first, so minutes,"
	@echo "                 not in test or ci"
	@echo "test-brill-percept"
	@echo "                 the same for the Brill tagger that starts from the perceptron, a diagnostic; trains"
	@echo "                 the perceptron first, then five more for the folds, so about five minutes"
	@echo "test-confinement"
	@echo "                 run the real claude as handoff-run runs it, and fail unless it is confined: it reads"
	@echo "                 no decoy outside its directory, writes none outside it, sees no CLAUDE.md and answers"
	@echo "                 the request it was given; stamps .label/confinement.json; needs claude and its login,"
	@echo "                 so not in test or ci; run it before any Opus round"
	@echo "test-ewt         fail if deslag's tagger scores under the pinned counts on the treebank's dev"
	@echo "                 set; fetches the treebank, so the network, and not in test or ci"
	@echo "test-exam        fail if deslag's tagger is under a gate on the dev or holdout gold or misses a"
	@echo "                 word of the must-pass list; the holdout prints pass or fail per metric; then the"
	@echo "                 Metrics of test-owner; run it when src/tag/ or tests/gold/ changes"
	@echo "test-fast        deslag's unit tests and every test binary but the slow one, at once, in the fast"
	@echo "                 profile; run it after each edit to product code"
	@echo "test-owner       print deslag's score on the owner's hand-tagged gold, tests/gold/owner.conllu, as its own"
	@echo "                 report-only set, never pooled with dev; fails only when the exam cannot run"
	@echo "test-label       score every voter's tags under .label/dev and .label/owner with deslag-exam, as the"
	@echo "                 gold they came from; reads what generate-label-dev and -owner wrote, calls no model"
	@echo "test-percept     train the perceptron on the treebank's train set, grade it on the dev and owner sets with"
	@echo "                 deslag-exam and compare it with deslag; generates first, so minutes, not in test or ci;"
	@echo "                 the learning curve is $(TRAIN)/run.sh curve"
	@echo "test-product     every product test: test-fast's, the slow binary's and deslag's doctests, in the"
	@echo "                 fast profile; run it before opening a PR; what CI's test job runs"
	@echo "test-python      test how batches are built and published, how sentences are labelled with models, and"
	@echo "                 the exam's trainers and run.sh; offline, local repositories, about two minutes, so not"
	@echo "                 in test or ci: its own workflow runs it on every pull request"
	@echo "test-scanners    fetch the crates Cargo.lock names and those of $(CRATES)/c/Cargo.lock, then sweep deslag's"
	@echo "                 src and tools and the Rust crates, and the C and C++ crates, with deslag-sweep, and fail"
	@echo "                 on any non-zero exit; prints the sweep's TOML; also reads the comments of the Rust crates"
	@echo "                 as prose and checks they are written back as found; needs the network, so not in test;"
	@echo "                 ci runs it"
	@echo "test-shapes      grade the five taggers generate-shapes trained on the dev sets, the owner set, the gates,"
	@echo "                 the must-pass list and the tic list, compare them in pairs, and write .train/shapes.tsv;"
	@echo "                 generates first, so minutes, not in test or ci; never scores the holdout or the test file"
	@echo "test-shapes-milestone"
	@echo "                 MILESTONE=\"AFTER BEFORE\", two candidates generate-shapes trained, scored once on the"
	@echo "                 holdout gold and the treebank's test file: aggregates and their paired compare only, into"
	@echo "                 .train/milestone; refuses any other number of candidates, or a second run; not in test or ci"
	@echo "test-silver      check every silver batch of the unpacked image against what it recorded, then hold the"
	@echo "                 live ones to the rules that never lapse; passes when the image has no silver; test-blobs"
	@echo "                 runs it"
	@echo "test-spacy       score spaCy on the treebank's dev set with deslag-exam; generates the import"
	@echo "                 first, so minutes, and not in test or ci"
	@echo "test-ticlist-brill-deslag"
	@echo "                 score the Brill tagger that starts from deslag's readings on the tic list; generates"
	@echo "                 first, so minutes, and not in test or ci"
	@echo "test-ticlist-brill-percept"
	@echo "                 the same for the Brill tagger that starts from the perceptron"
	@echo "test-ticlist-percept"
	@echo "                 score the perceptron on the tic list, tests/gold/ticlist.tsv, with deslag-exam; generates"
	@echo "                 first, so minutes, and not in test or ci"
	@echo "test-tier        fetch the corpus's big tier, run the tests that read it, and check the gold sets' seen"
	@echo "                 sidecars against their fixtures; needs the network, so not in test; test-blobs runs it"
	@echo "test-time        fetch the corpus's big tier, build deslag and the timer in release, and fail unless"
	@echo "                 reading the tier runs at 5 MB a second or more, checking one small file takes at most"
	@echo "                 1 s and the binary is under 200 MB, the bounds of docs/design/deslag.desired.md;"
	@echo "                 minutes, on a quiet machine, and needs the network, so not in test; test-blobs runs it"
	@echo "test-tools       the tests of the crates under tools/, at once in the fast profile, their doctests"
	@echo "                 and deslag-sweep's tests; not a product tier, so not in ci-fast; run it when tools/"
	@echo "                 changes; CI's tools job"
	@echo "check            run every check that gates CI: fmt, clippy, deslag, doc, typos"
	@echo "check-clippy     clippy with warnings denied, tests included"
	@echo "check-deslag     run deslag on this repository's own Markdown"
	@echo "check-doc        build the docs with warnings denied"
	@echo "check-fmt        rustfmt in check mode"
	@echo "check-msrv       cargo check on the rust-version in Cargo.toml, installing that toolchain with rustup if"
	@echo "                 missing; a second toolchain, so not part of check or ci, and CI's msrv job runs it"
	@echo "check-publish    cargo publish --dry-run; slow, so not part of check"
	@echo "check-release    fail while a lint, setting, redirect or catalogue phrase has since \"next\", a"
	@echo "                 since names a release above the crate version, the crate version is a"
	@echo "                 pre-release or has a build part, a tests/configs/ directory is above it, or the"
	@echo "                 newest tests/configs/ directory leaves out a setting; deslag-release prep fixes"
	@echo "                 all of these, so not part of check, and the release workflow runs it"
	@echo "check-typos      spell check the tree"
	@echo "clean            remove everything make created"
	@echo "clean-blobs      remove the fetched big tier, edits not yet published too, and crane"
	@echo "clean-crates     remove the vendored crates"
	@echo "clean-ewt        remove the fetched treebank"
	@echo "clean-harper     remove the fetched Harper model"
	@echo "clean-label      remove what the generate-label-* targets wrote under .label; the ledger of what they"
	@echo "                 spent is in a state directory outside the checkout, and stays (an old"
	@echo "                 .label/ledger.tsv stays too, to be imported once)"
	@echo "clean-spacy      remove the installed spaCy and what it wrote"
	@echo "clean-train      remove what the generate-* targets for the learners and their tests wrote"
	@echo "ci               preflight, check, build, test, test-blobs, test-scanners, with --locked; the ci"
	@echo "                 workflow runs these parts as parallel jobs and the release runs this target; not"
	@echo "                 test-python, which the python workflow runs on every pull request"
	@echo "ci-fast          the gate to run before a push, about 40 seconds warm: preflight, check, test-exam"
	@echo "                 and test-product; ci runs the rest"
	@echo "fix              apply every automatic fix: fmt, clippy, golden set, test output"
	@echo "fix-catalog      rewrite banned_phrases' catalogue counts, and the image it names, from the big"
	@echo "                 tier; fetches the image first, needs the network, so not in fix"
	@echo "fix-clippy       apply clippy's suggested fixes"
	@echo "fix-fmt          rustfmt in place"
	@echo "fix-golden       rewrite tests/golden from what each lint finds in the corpus, and"
	@echo "                 tools/*/tests/golden from what deslag-corpus, deslag-exam and deslag-sweep print"
	@echo "fix-test-output  rewrite the .stderr and .json files of tests/cases"
	@echo "preflight        report what must be installed before a build can succeed"
	@echo "install          install what preflight reports missing, where cargo can; the rest by hand"
	@echo "fetch-blobs      unpack the image $(BLOBSTORE)/blobs.lock pins into .blobs/unpacked"
	@echo "fetch-crates     vendor the crates Cargo.lock names into .crates/vendor, and those of $(CRATES)/c/Cargo.lock"
	@echo "                 into .crates/c/vendor, for test-scanners to sweep; needs the network"
	@echo "fetch-ewt        fetch the UD English Web Treebank that $(EWT)/ewt.lock pins into .ewt"
	@echo "fetch-harper     fetch the Harper tagger model that $(HARPER)/harper.lock pins into .harper"
	@echo "fetch-spacy      install the spaCy and model $(SPACY)/requirements.lock pins into .spacy; a few GB"
	@echo "generate-brill   train the Brill tagger on the treebank's train set and tag the dev and owner sets into .train,"
	@echo "                 for deslag-exam's --import; fetches the treebank first; minutes, so not in ci"
	@echo "generate-brill-deslag"
	@echo "                 train the Brill tagger on the treebank's train set from deslag's own readings and tag"
	@echo "                 the dev and owner sets into .train; fetches the treebank first; a minute, so not in ci"
	@echo "generate-brill-percept"
	@echo "                 the same from the perceptron's tags, cross-fitted over five folds by document; a few"
	@echo "                 minutes, so not in ci"
	@echo "generate-label-audit"
	@echo "                 pick 50 sentences of .label/draw500's labels at random for the owner to review"
	@echo "generate-label-cost"
	@echo "                 draw 500 training sentences, tag them with every voter and spaCy, adjudicate, and"
	@echo "                 print dollars and minutes per thousand sentences; needs the big tier, spaCy, a key"
	@echo "                 and MAX_USD of budget, so not in ci; LABEL_FLAGS reach its judge step (--strict),"
	@echo "                 LABEL_TAG_FLAGS its tag step"
	@echo "generate-label-dev"
	@echo "                 have the voters tag deslag's dev gold's sentences, blind, into .label/dev; needs"
	@echo "                 OPENROUTER_API_KEY; MAX_USD caps the ledger, kept in a state directory shared by every"
	@echo "                 checkout; LABEL_FLAGS reach label.py"
	@echo "generate-label-judge-dev"
	@echo "                 merge the voters' tags of .label/dev, have Claude settle the disputes, and finish;"
	@echo "                 needs OPENROUTER_API_KEY; LABEL_INTO names the output; with --spacy, merge-spacy,"
	@echo "                 after the plain merge, whose answers it reuses; LABEL_FLAGS=\"--settle-from merge\" with"
	@echo "                 another LABEL_INTO reuses them only where every voter's codes are the same, and only"
	@echo "                 for a merge with the same model voters; LABEL_FLAGS=--strict exits 3 on open items"
	@echo "                 (make reports any failure as 2 and prints the code as Error N; to branch on judge's"
	@echo "                 6, a wait for the harness, run label.py judge itself)"
	@echo "generate-label-judge-owner"
	@echo "                 the same for .label/owner"
	@echo "generate-label-owner"
	@echo "                 the same for the owner's gold, tests/gold/owner.conllu, into .label/owner"
	@echo "generate-label-report-dev"
	@echo "                 grade .label/dev's merge against the dev gold: each voter, the agreed words, the"
	@echo "                 adjudicated ones and the pipeline, with sentence-bootstrap intervals"
	@echo "                 LABEL_REPORT_FLAGS=\"--versus merge\" adds the paired difference from that merge"
	@echo "generate-label-report-owner"
	@echo "                 the same for .label/owner against the owner's gold"
	@echo "generate-label-spacy"
	@echo "                 tag .label/dev and .label/owner with spaCy and record it as a run for judge"
	@echo "                 --spacy; needs the sets tagged first, and fetches spaCy; minutes"
	@echo "generate-percept train the perceptron on the treebank's train set and tag the dev and owner sets into .train,"
	@echo "                 for deslag-exam's --import; fetches the treebank first; minutes, so not in ci"
	@echo "generate-shapes  train the perceptron's replace and hybrid shapes and the Brill tagger that starts from deslag's"
	@echo "                 readings, on the treebank's train set with and without the silver batch's train split, tuned"
	@echo "                 on its tune split, and tag the dev and owner sets into .train/shapes; fetches the treebank"
	@echo "                 and the big tier first; minutes, so not in ci"
	@echo "generate-weights write src/tag/weights.txt, the weights the Rust tagger carries, from the p-hyb-s model"
	@echo "                 generate-shapes left in .train/shapes; run it with Python 3.13; the file is committed"
	@echo "generate-silver-assemble"
	@echo "                 put the labelled parts under $(SILVER_DIR) together as the batch SILVER_NAME, and check"
	@echo "                 it: a draft into SILVER_DRAFT_DIR/SILVER_NAME ($(SILVER_DRAFT_DIR)), or, when"
	@echo "                 SILVER_BUILD_FLAGS has --audit DIR --archive-sha256 SHA, the batch into"
	@echo "                 SILVER_BATCH_DIR/SILVER_NAME ($(SILVER_BATCH_DIR)); the labels' licence is"
	@echo "                 SILVER_ANNOTATIONS_LICENSE ($(SILVER_ANNOTATIONS_LICENSE)); calls no model"
	@echo "generate-silver-draw"
	@echo "                 draw the silver set's sentences once, dealt into SILVER_PARTS parts under $(SILVER_DIR);"
	@echo "                 reads the big tier; calls no model"
	@echo "generate-silver-part"
	@echo "                 PART=NN: have the three voters tag part NN at once, then spaCy; needs OPENROUTER_API_KEY;"
	@echo "                 MAX_USD caps the ledger; LABEL_FLAGS reach label.py tag; the Opus round after it is"
	@echo "                 label.py judge and handoff-run"
	@echo "generate-spacy   tag the treebank's dev set with spaCy into .spacy, for deslag-exam's --import;"
	@echo "                 fetches the treebank and spaCy first; minutes, so not in ci"
	@echo "publish-blobs    push .blobs/unpacked as the next image and pin it in blobs.lock"

# ---------------------------------------------------------------------------
# build

build: preflight
	cargo build $(CARGO_FLAGS) --workspace --all-features
	cargo build $(CARGO_FLAGS) $(SWEEP) $(SWEEP_TARGET)

# Harvests, stages and packs each batch a manifest names into .blobs/unpacked,
# completing a seed first, and fails unless it comes to what the manifest
# expects. Needs GH_TOKEN or a gh login for GitHub sources. The publish-blobs
# workflow runs this before it publishes; see $(BLOBSTORE)/blobs.md.
build-batches: fetch-blobs
	@$(BLOBSTORE)/batches.sh build

# The release builds the generate-label-* targets run: deslag-gold, which reads, merges and grades, and
# deslag-exam, which makes the token files. Not in help: it is a step of the targets that call it.
build-label: preflight
	cargo build $(CARGO_FLAGS) --release -p deslag-exam --bin deslag-gold --bin deslag-exam

build-release: preflight
	cargo build $(CARGO_FLAGS) --workspace --all-features --release

# ---------------------------------------------------------------------------
# test

# The exam's gates, the product tests and the tooling suite. It does not need a fetch, so a fresh clone passes.
test: preflight test-exam test-product test-tools

# The big tier's checks and tests, which a plain cargo test ignores so that it runs offline and with no
# login, then the timing check. The time workflow runs the timing check alone, on its own runner.
test-blobs: preflight fetch-blobs test-silver test-tier test-time

# The Brill tagger's unit tests, then the exam's full report on the dev and owner sets for it and for its
# initial tagger, and `compare` against deslag's tagger, the initial tagger and, if test-percept
# ran, the perceptron, from the import files generate-brill wrote. The runs are saved beside them.
# Not part of test: it needs the treebank and minutes.
test-brill: generate-brill
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(TRAIN)/run.sh test-brill

# The same for the Brill tagger that starts from deslag's readings and the one that starts from the
# perceptron: the unit tests, then the exam's full report on the dev and owner sets, `compare` against deslag,
# the perceptron and the first Brill tagger as far as their runs exist, and for deslag's dev set the
# gates of tests/gold/gates.toml and the must-pass list, whose misses are printed and do not stop
# the target. Not part of test: it needs the treebank and minutes.
test-brill-deslag: generate-brill-deslag
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(TRAIN)/run.sh test-brill-deslag

test-brill-percept: generate-brill-percept
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(TRAIN)/run.sh test-brill-percept

# The probe of the confinement the Opus rounds rely on, with the real claude and the invocation handoff-run
# uses: decoys outside its directory, a write outside it, the user's CLAUDE.md, and a control marker in its
# own request. It stamps .label/confinement.json, which handoff-run reads, and fails unless every assertion
# holds. Needs claude on PATH and its login, so not in test or ci; run it before the first Opus round.
test-confinement: preflight
	python3 $(LABEL)/label.py probe-confinement

# The treebank's dev set against the counts tests/gold/gates.toml pins for deslag's tagger. Any
# drop fails. Not part of test or ci: it needs the network to fetch the treebank.
test-ewt: preflight fetch-ewt
	cargo run $(CARGO_FLAGS) --quiet -p deslag-exam -- gate --gates tests/gold/gates.toml ewt-dev

# The gates of tests/gold/gates.toml on the dev gold, the must-pass list and the holdout gold, which
# print a table of counts for dev, the words missed for mustpass and a pass or fail per metric for
# holdout, in the fast profile. A gate is raised by hand, in the change that earns it; there is no
# fix- target. The golden tag stream is a test of test-fast.
test-exam: preflight
	cargo run $(CARGO_FLAGS) --profile fast --quiet -p deslag-exam -- gate --gates tests/gold/gates.toml dev mustpass holdout
	@CARGO_FLAGS="$(CARGO_FLAGS) --profile fast" $(SCRIPTS)/owner-score.sh --metrics

# Tier 0: deslag's unit tests and every test binary under tests/ but the slow one, which Cargo.toml
# declares `test = false`, at once in the fast profile. A new test file lands here.
test-fast: preflight
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(SCRIPTS)/test-at-once.sh fast -p deslag

# The owner's hand-tagged gold, scored on its own and never pooled with the dev gold: it was drawn
# differently (`deslag-gold rank`, the sentences the tagger was least sure of), so pooling biases
# both. It does not gate anything; the set is small and its intervals are wide, so this prints a report and
# fails only when the exam cannot run. Not a gates.toml set: `gate` prints counts, with no strata and
# no intervals. Claude proposed the tags of some of these sentences before the owner checked them, so
# a Claude adjudicator's score on this set may read high. test-exam and ci-fast print its Metrics block
# after the gate, so the gate result stays on screen.
test-owner: preflight
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(SCRIPTS)/owner-score.sh

# Every voter's tags in .label/dev and .label/owner, scored by `deslag-exam score --import` against the
# gold the sample was made from, which is the voter's accuracy on it before any merge. Reads what the
# generate-label-* targets wrote and does not call a model. Not part of test: it needs them to have run. A voter
# that abstained on a sentence does not have tags for it, which the import cannot score: it says so and goes
# on, and generate-label-report-* grades it on the sentences it answered.
test-label: preflight
	@for set in dev owner; do \
	    for tags in .label/$$set/tags/*.conllu; do \
	        [ -f "$$tags" ] || { echo "no tags under .label/$$set; run generate-label-$$set first" >&2; exit 1; }; \
	        echo "$$tags"; \
	        cargo run $(CARGO_FLAGS) --release --quiet -p deslag-exam -- score --gold tests/gold/$$set.conllu --import "$$tags" \
	            || echo "$$tags: not scored here; it may be missing sentences the voter abstained on, which the report grades"; \
	    done; \
	done

# The perceptron's unit tests, then the exam's full report on the dev and owner sets for it, and `compare`
# against deslag's tagger, from the import files generate-percept wrote. The runs are saved beside
# them. Not part of test: it needs the treebank and minutes. The curve is run by hand.
test-percept: generate-percept
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(TRAIN)/run.sh test

# Tier 1: every product test, at once in the fast profile, then deslag's doctests. One cargo build
# selects test-fast's binaries and the slow one: `--test '*'` names every test target, the
# `test = false` one too, where --all-targets and --tests leave it out.
test-product: preflight
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(SCRIPTS)/test-at-once.sh fast -p deslag --lib --bins --test '*'
	cargo test $(CARGO_FLAGS) --profile fast -p deslag --doc

# The weights file src/tag/weights.txt, written from the p-hyb-s model generate-shapes left. Python 3.13,
# whose Unicode tables the file's digit ranges come from. Not part of test or ci: the file is committed
# and test-python checks it against the golden.
generate-weights: preflight-python
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(TRAIN)/run.sh generate-weights

# The shapes' unit tests, then the exam's report, gates, must-pass list and tic list for each of the five
# taggers on the dev sets and the owner set, `compare` in pairs, and the tables .train/shapes.tsv,
# .train/shapes.pairs.tsv and .train/shapes.tuning.tsv. Never scores the holdout or the treebank's test
# file. Not part of test: it needs the treebank, the big tier and minutes.
test-shapes: generate-shapes
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(TRAIN)/run.sh test-shapes

# The milestone read: the two candidates MILESTONE names, AFTER then BEFORE, from the models
# generate-shapes left, on the holdout gold and the treebank's test file, once, after the table on
# the dev sets is final. Aggregates and the paired `compare` only, into .train/milestone; run.sh
# refuses any other number of candidates and a second run. Not part of test or ci.
test-shapes-milestone: preflight fetch-ewt
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(TRAIN)/run.sh milestone $(MILESTONE)

# The scripts under scripts/blobstore, run against git repositories the tests
# make, scripts/train, run with made-up sentences and stand-ins for cargo, and scripts/label,
# run against a stand-in for OpenRouter and the real deslag-gold: no network, no login, no key,
# no treebank. Minutes of git, so not in test or ci; the python workflow runs it, on Python 3.13, on
# every pull request and push to main. The deslag-gold and deslag-exam it runs link most of the
# repository, so a filter on paths drifts out of date; the repository is public and the minutes are free.
# DESLAG_EXAM_REQUIRED makes a test that needs deslag-exam fail without it, where run by hand it skips.
test-python: preflight-python
	cargo build $(CARGO_FLAGS) --quiet -p deslag-exam --bin deslag-gold --bin deslag-exam
	python3 -m unittest discover -b -s $(BLOBSTORE) -p 'test_*.py'
	DESLAG_EXAM_REQUIRED=1 python3 -m unittest discover -b -s $(TRAIN) -p 'test_*.py'
	python3 -m unittest discover -b -s $(LABEL) -p 'test_*.py'

# Sweeps deslag's source and the vendored crates of Cargo.lock with deslag-sweep, which checks the
# comment scanners against the real lexers, and fails on any non-zero exit: the scanners differ from a
# lexer, or the sweep cannot run. Then one of deslag's tests reads every comment of those crates as a
# region of prose and checks that each is written back as the file holds it; it prints the counts. It
# then sweeps the C and C++ of the crates that $(CRATES)/c/Cargo.lock names, once as C and once as C++,
# since each grammar judges a different set of headers. It prints the sweep's TOML, so a log shows
# what was swept. All runs are debug builds. Needs the network for the crates, so not in test; ci
# runs it.
test-scanners: preflight fetch-crates
	cargo run $(CARGO_FLAGS) --quiet $(SWEEP) $(SWEEP_TARGET) -- rust src tools
	cargo run $(CARGO_FLAGS) --quiet $(SWEEP) $(SWEEP_TARGET) -- rust .crates/vendor
	cargo test $(CARGO_FLAGS) --lib -- --ignored --nocapture vendored_crates
	cargo run $(CARGO_FLAGS) --quiet $(SWEEP) $(SWEEP_TARGET) -- c .crates/c/vendor
	cargo run $(CARGO_FLAGS) --quiet $(SWEEP) $(SWEEP_TARGET) -- cpp .crates/c/vendor

# The silver batches of the unpacked image, which need only the voters' snapshot each carries:
# `silver check` takes each batch, the retired ones too, against what it recorded and nothing of the
# machine it runs on, so a batch that passed once passes forever, on any machine. (The paths of the
# machine that made a batch are scanned for only where it is made, by `silver build` and `silver build
# --check-part`.) `silver standing` holds the live ones to the two rules that never lapse, no
# repository that is reserved now and no fixture that is excluded now, and says how to clear a failure.
# Both pass when the image does not have a silver/ directory. test-blobs runs it, after the fetch.
test-silver: preflight fetch-blobs
	cargo run $(CARGO_FLAGS) --quiet -p deslag-exam --bin deslag-gold -- silver check
	cargo run $(CARGO_FLAGS) --quiet -p deslag-exam --bin deslag-gold -- silver standing

# The exam's full report for spaCy on the treebank's dev set: the import file from generate-spacy,
# scored on deslag's tokens. The saved run goes beside it, for `deslag-exam compare`. Not part
# of test: it needs the network, a few GB and minutes.
test-spacy: generate-spacy
	cargo run $(CARGO_FLAGS) --quiet -p deslag-exam -- score --gold $(EWT_DEV) --import .spacy/ewt-dev.import.conllu --save .spacy/ewt-dev.run.json

# The tic list read by each Brill tagger: the token skeleton of the English fixtures, with deslag's
# readings of it for the tagger that starts from them, goes through the tagger generate-brill-deslag
# or generate-brill-percept trained, and `deslag-exam ticlist score` reads the import it writes,
# beside the saved run and report in .train. Not part of test or ci: it needs the treebank and
# minutes.
test-ticlist-brill-deslag: generate-brill-deslag
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(TRAIN)/run.sh ticlist-brill-deslag

test-ticlist-brill-percept: generate-brill-percept
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(TRAIN)/run.sh ticlist-brill-percept

# The tic list, tests/gold/ticlist.tsv, read by the perceptron: the token skeleton of the English
# fixtures goes through the perceptron generate-percept trained, and `deslag-exam ticlist score` reads
# the import it writes, beside the saved run and report in .train. Not part of test or ci: it needs the
# treebank and minutes.
test-ticlist-percept: generate-percept
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(TRAIN)/run.sh ticlist

# The tests that read the unpacked big tier and are ignored by a plain cargo test, then the gold sets'
# seen sidecars against their fixtures.
test-tier: preflight fetch-blobs
	cargo test $(CARGO_FLAGS) -p deslag-corpus --test blobs -- --ignored
	cargo test $(CARGO_FLAGS) -p deslag-exam --test seen -- --ignored

# Builds the deslag binary and the timer in release, prints how long reading and tagging the big tier
# take, how long the binary takes to check one small file, and its size, and fails when one is over its
# bound: the tier read at 5 MB a second, rounded up to a whole second; 1 s; 200 MB. The bounds are the
# Performance Characteristics of docs/design/deslag.desired.md, which are about a release build, and
# the timer does not judge a debug build. It needs the machine to itself, so the time workflow runs it alone
# on a runner.
test-time: preflight fetch-blobs
	cargo build $(CARGO_FLAGS) --release -p deslag --bin deslag
	cargo run $(CARGO_FLAGS) --release -p deslag-corpus -- --tier blobs time --check \
	        --deslag $(or $(CARGO_TARGET_DIR),target)/release/deslag

# The tooling suite, beside the product tiers and not one of them: the tests of the crates under
# tools/, at once in the fast profile, their doctests, then the sweep's tests.
test-tools: preflight
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(SCRIPTS)/test-at-once.sh fast -p deslag-corpus -p deslag-exam -p deslag-release
	cargo test $(CARGO_FLAGS) --profile fast -p deslag-corpus -p deslag-exam -p deslag-release --doc
	cargo test $(CARGO_FLAGS) $(SWEEP) $(SWEEP_TARGET)

# ---------------------------------------------------------------------------
# check

check: check-fmt check-clippy check-deslag check-doc check-typos

# --all-targets leaves out a test declared `test = false`, so the slow binary is named on a line of
# its own.
check-clippy: preflight
	cargo clippy $(CARGO_FLAGS) --workspace --all-features --all-targets -- -D warnings
	cargo clippy $(CARGO_FLAGS) --workspace --all-features --test slow -- -D warnings
	cargo clippy $(CARGO_FLAGS) $(SWEEP) $(SWEEP_TARGET) --all-targets -- -D warnings

# The debug build of deslag, run against .agents/deslag.toml, with the change from where origin/main
# and HEAD meet, so that an allow entry the change adds or changes gets a notice. It is empty on
# main.
check-deslag: preflight
	cargo run $(CARGO_FLAGS) --quiet -- check --base origin/main

# rustdoc has warnings of its own, broken links say, that clippy never sees.
check-doc: preflight
	RUSTDOCFLAGS="-D warnings" cargo doc $(CARGO_FLAGS) --workspace --all-features --no-deps
	RUSTDOCFLAGS="-D warnings" cargo doc $(CARGO_FLAGS) $(SWEEP) $(SWEEP_TARGET) --no-deps

check-fmt: preflight
	cargo fmt -- --check
	cargo fmt $(SWEEP) -- --check

# The floor Cargo.toml's rust-version declares, checked on that release: the one place the version is
# written is Cargo.toml, and scripts/check-msrv.sh reads it. A second toolchain, so out of check, ci and
# ci-fast; CI's msrv job runs it.
check-msrv: preflight
	@$(SCRIPTS)/check-msrv.sh

# Builds from the packaged crate, which catches a file that `exclude` dropped
# but the build needs. Too slow for `check`; the release workflow runs it.
# deslag is the one package that publishes; the crates under tools/ never do.
check-publish: preflight
	cargo publish $(CARGO_FLAGS) --dry-run --all-features -p deslag

# Fails while a lint, setting, redirect or catalogue phrase has since = "next", while a since
# names a release above the crate version, and while the crate version is a pre-release or has a
# build part: a release is X.Y.Z. It also fails while a tests/configs/ directory is above the crate
# version, or the newest leaves out a setting. `deslag-release prep` fixes all of these, so `check`
# cannot run this. It runs every ignored test in tests/since.rs and tests/frozen.rs: those are the
# release-time checks, so a new one there rides along. It runs both files whatever fails, so one
# run names every check left.
check-release: preflight
	cargo test $(CARGO_FLAGS) --all-features --no-fail-fast --test since --test frozen -- --ignored

check-typos: preflight
	typos

# ---------------------------------------------------------------------------
# clean

# Left on purpose: .gold, .pool and .lexicon. No target writes them; deslag-gold and
# scripts/lexicon/generate.sh do, run by hand, and .gold holds paid model replies and the adjudication,
# which cannot be rebuilt for free.
clean: clean-blobs clean-crates clean-ewt clean-harper clean-label clean-spacy clean-train
	cargo clean

# .blobs is what fetch-blobs unpacks and .tools is where blobs.sh installs crane.
clean-blobs:
	rm -rf .blobs .tools

# .crates is what fetch-crates vendors, and .crates.new.* what a killed fetch leaves.
clean-crates:
	rm -rf .crates .crates.new.*

# .ewt is what fetch-ewt downloads, and .ewt.new.* what a killed fetch leaves.
clean-ewt:
	rm -rf .ewt .ewt.new.*

# .harper is what fetch-harper downloads.
clean-harper:
	rm -rf .harper

# .label is what the generate-label-* targets write: the voters' replies, tags, merges and reports. The
# ledger of what the models cost lives in the state directory ($LABEL_STATE, or
# ${XDG_STATE_HOME:-$HOME/.local/state}/deslag-label), outside every checkout, so this leaves it alone;
# delete it there by hand to start the count again. A .label/ledger.tsv from before is kept: it is
# imported into the state directory the first time that does not have a ledger.
clean-label:
	@if [ -d .label ]; then find .label -mindepth 1 -maxdepth 1 ! -name ledger.tsv -exec rm -rf {} +; fi

# .spacy is the venv fetch-spacy installs, with what generate-spacy and test-spacy write beside it.
clean-spacy:
	rm -rf .spacy

# .train is what the generate-* targets for the learners and their tests write: the baselines, the weights,
# the rules, the import files and the saved runs. All of it derives from the treebank and none of it is committed.
clean-train:
	rm -rf .train

# ---------------------------------------------------------------------------
# ci, fix, preflight, fetch, publish

# A target-specific variable reaches the prerequisites, so every cargo call
# under ci is --locked.
ci: CARGO_FLAGS += --locked
ci: preflight check build test test-blobs test-scanners

# The pre-push gate, product only. Preflight stays first, as in every gate: it does not cost
# anything and is how a new machine or worktree learns what it lacks. test-exam and
# test-product run in Cargo.toml's fast profile. test-tools, the slowest offline set,
# the big tier and test-python are left to CI.
ci-fast: CARGO_FLAGS += --locked
ci-fast: preflight check test-exam test-product

fix: fix-fmt fix-clippy fix-golden fix-test-output

fix-clippy: preflight
	cargo clippy $(CARGO_FLAGS) --workspace --all-features --all-targets --fix --allow-dirty --allow-staged
	cargo clippy $(CARGO_FLAGS) --workspace --all-features --test slow --fix --allow-dirty --allow-staged
	cargo clippy $(CARGO_FLAGS) $(SWEEP) $(SWEEP_TARGET) --all-targets --fix --allow-dirty --allow-staged

fix-fmt: preflight
	cargo fmt
	cargo fmt $(SWEEP)

# Accepts whatever the lints find and deslag-corpus prints now, so read the diff
# before committing it.
fix-golden: preflight
	DESLAG_FIX_GOLDEN=1 cargo test $(CARGO_FLAGS) --profile fast --workspace --all-features --test golden
	DESLAG_FIX_GOLDEN=1 cargo test $(CARGO_FLAGS) $(SWEEP) $(SWEEP_TARGET)

# Rewrites the counts of banned_phrases' catalogue from the big tier, and its measured_on from
# blobs.lock, so read the diff before committing it. The publish-blobs workflow runs it, through
# blobstore/remeasure.sh, after it publishes, so a new image leaves the branch green; remeasure.sh
# lists the files it writes.
fix-catalog: preflight fetch-blobs
	DESLAG_FIX_CATALOG=1 cargo test $(CARGO_FLAGS) -p deslag-corpus --test blobs -- --ignored the_catalogue_counts

# Accepts whatever deslag prints now, so read the diff before committing it.
fix-test-output: preflight
	DESLAG_FIX_TEST_OUTPUT=1 cargo test $(CARGO_FLAGS) --profile fast --all-features --test cases

preflight:
	@$(SCRIPTS)/preflight.sh

# preflight, and python3 must be PYTHON_VERSION.
preflight-python:
	@$(SCRIPTS)/preflight.sh $(PYTHON_VERSION)

# ---------------------------------------------------------------------------
# install

install:
	@$(SCRIPTS)/install.sh

# The corpus's big tier, from the OCI image $(BLOBSTORE)/blobs.lock pins; see
# $(BLOBSTORE)/blobs.md. A stamp that matches the lock is the whole check.
fetch-blobs:
	@$(BLOBSTORE)/blobs.sh fetch

# The crates Cargo.lock names, and the C and C++ corpus of $(CRATES)/c, vendored for test-scanners; see
# $(CRATES)/fetch.sh, which takes any manifest and a directory under .crates. A stamp that matches the
# lock is the whole check.
fetch-crates:
	@$(CRATES)/fetch.sh fetch Cargo.toml .crates/vendor
	@$(CRATES)/fetch.sh fetch $(CRATES)/c/Cargo.toml .crates/c/vendor

# The treebank the exam grades on, from the release $(EWT)/ewt.lock pins. Nothing in ci reads it. A
# stamp that matches the lock is the whole check.
fetch-ewt:
	@$(EWT)/fetch.sh fetch

# Harper's tagger model, from the commit $(HARPER)/harper.lock pins. It is for measuring only and is
# never checked in or shipped. Nothing in ci reads it. A stamp that matches the lock is the whole
# check.
fetch-harper:
	@$(HARPER)/fetch.sh fetch

# spaCy, the exam's ceiling candidate, in a venv under .spacy that only $(SPACY)/run.sh reads, from
# the packages $(SPACY)/requirements.lock pins. A stamp that matches the lock is the whole check.
fetch-spacy:
	@$(SPACY)/run.sh fetch

# The baselines (deslag's tagger and the most-common tag, saved as runs), then the Brill tagger
# trained on the treebank's train set, its rules cut off on the treebank's dev set, tagging deslag's
# tokens of the dev and owner sets into .train/*.brill.import.conllu, and its initial tagger alone into
# .train/*.brillinit.import.conllu, for `deslag-exam score --import`. The model is
# .train/brill.model.json and the rules .train/brill.rules.txt. Nothing in ci reads or runs it.
generate-brill: preflight fetch-ewt
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(TRAIN)/run.sh generate-brill

# The baselines, then deslag's readings of the treebank's train set and the dev and owner sets, from
# `deslag-exam readings`, and the Brill tagger trained on them: deslag's `Sure` words frozen, a rule
# picking only among the tags deslag keeps, its rules cut and its confidence counted on the
# treebank's dev set. It tags the dev and owner sets into .train/*.brilldeslag.import.conllu; the model is
# .train/brilldeslag.model.json, its rules .train/brilldeslag.rules.txt and what its confidence
# rests on .train/brilldeslag.evidence.tsv. Nothing in ci reads or runs it.
generate-brill-deslag: preflight fetch-ewt
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(TRAIN)/run.sh generate-brill-deslag

# The perceptron generate-percept trains, then the Brill tagger that starts from its tags: each
# training sentence is tagged by a perceptron trained on the other four of five folds, split by
# document, and the rules are cut and the confidence counted on the treebank's dev set. The files
# are .train/*.brillpercept.*. A diagnostic only, since the perceptron ships weights. Nothing in ci
# reads or runs it.
generate-brill-percept: preflight fetch-ewt
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(TRAIN)/run.sh generate-brill-percept

# The 50 sentences of the 500-sentence draw's labels that the owner reviews, drawn at random by a seed
# from .label/draw500/merge/labelled.conllu into .label/draw500/merge/audit.conllu, each its own pick_id.
# Run generate-label-cost first. Does not call a model.
generate-label-audit: build-label
	$(GOLD_BIN) --dir .label/draw500 audit --count 50

# 500 training sentences, 205 each from the human and llm tiers (120 prose, 45 list-item, 25 heading, 15
# table-cell) and 90 from the mixed tier (30, 25, 20, 15), which is what the mixed tier can give under
# the per-file and per-repository limits: its whole capacity is about 100, and it holds fewer prose
# sentences than the other contexts once the others are drawn. Non-prose contexts are still over half of
# what is drawn, tagged by every voter
# and spaCy, merged and adjudicated by Claude, then the dollars and minutes each run took per thousand
# sentences in .label/draw500/cost.tsv. The one target that spends on sentences nobody grades, and the
# one that fixes the price of labelling the rest. Reads the big tier. Not in ci: it needs the key, spaCy
# and the network. Its labels are the only ones that may train a model (`--trains yes`, which refuses a
# sentence with the text of one of dev or owner). LABEL_FLAGS reach the judge step, so LABEL_FLAGS=--strict
# stops it with exit 3 when an item is left open, instead of leaving its sentence out; the voters' step
# takes LABEL_TAG_FLAGS, and a `--limit N` in LABEL_FLAGS, which only tag takes, so it limits the voters
# to N batches each (a smoke run, whose tags the judge step then refuses). The last line says how many
# words were left out.
generate-label-cost: build-label fetch-blobs fetch-spacy
	$(GOLD_BIN) --dir .label/draw500 draw --prefix cost --mix 120,45,25,15,120,45,25,15,30,25,20,15
	python3 $(LABEL)/label.py tag --dir .label/draw500 --max-usd $(MAX_USD) --gold-bin $(GOLD_BIN) $(LABEL_TAG_FLAGS) $(LABEL_LIMIT)
	$(LABEL)/spacy.sh .label/draw500
	python3 $(LABEL)/label.py judge --dir .label/draw500 --max-usd $(MAX_USD) --gold-bin $(GOLD_BIN) --trains yes $(LABEL_JUDGE_FLAGS)
	python3 $(LABEL)/label.py cost --dir .label/draw500

# Deslag's dev gold's sentences, as tokens with no tags, tagged blind by each voter of
# $(LABEL)/voters.json through OpenRouter into .label/dev/tags. The spend counts against MAX_USD over
# the whole of the ledger in the state directory. Needs OPENROUTER_API_KEY. LABEL_FLAGS reach label.py: try
# LABEL_FLAGS="--voter qwen --limit 1" first, or --dry-run to see a request without sending it.
generate-label-dev: build-label
	@mkdir -p .label/dev
	$(EXAM_BIN) tokens --gold tests/gold/dev.conllu --out .label/dev/sample.conllu
	python3 $(LABEL)/label.py tag --dir .label/dev --max-usd $(MAX_USD) --gold-bin $(GOLD_BIN) $(LABEL_FLAGS)

# The voters' tags of .label/dev merged, the disputed words settled by Claude, and the result finished
# into .label/dev/$(LABEL_INTO)/labelled.conllu. For the variant with spaCy as a fourth voter on the part
# of speech, run generate-label-spacy and then LABEL_INTO=merge-spacy LABEL_FLAGS=--spacy: the adjudicator
# answers each item the plain merge also had once, and that answer is reused, so the two differ by voting.
# For the same voters with one run again, write a merge of its own and keep the first untouched:
# LABEL_INTO=merge-again LABEL_FLAGS="--settle-from merge" reuses the plain merge's answer only for an
# item shown with the very same codes from every voter; any other item goes to the adjudicator. A merge
# whose model voters differ from the first's is refused: its answers were given with other codes in view.
# The spaCy variant of that merge: LABEL_INTO=merge-again-spacy LABEL_FLAGS="--spacy --settle-from merge-again".
# A word counts as agreed only when three model voters answered and agree; spaCy is never one of the
# three, and fewer goes to the adjudicator (LABEL_FLAGS=--min-voters N changes that).
# An item the adjudicator never settles leaves its sentence out of labelled.conllu and is counted; add
# --strict to LABEL_FLAGS to exit 3 instead.
generate-label-judge-dev: build-label
	python3 $(LABEL)/label.py judge --dir .label/dev --into $(LABEL_INTO) --max-usd $(MAX_USD) --gold-bin $(GOLD_BIN) $(LABEL_FLAGS)

generate-label-judge-owner: build-label
	python3 $(LABEL)/label.py judge --dir .label/owner --into $(LABEL_INTO) --max-usd $(MAX_USD) --gold-bin $(GOLD_BIN) $(LABEL_FLAGS)

# The same for the owner's gold, tests/gold/owner.conllu, into .label/owner.
generate-label-owner: build-label
	@mkdir -p .label/owner
	$(EXAM_BIN) tokens --gold tests/gold/owner.conllu --out .label/owner/sample.conllu
	python3 $(LABEL)/label.py tag --dir .label/owner --max-usd $(MAX_USD) --gold-bin $(GOLD_BIN) $(LABEL_FLAGS)

# Each voter, the words they agreed on, the words Claude decided and the pipeline, graded on the dev gold
# with 95% sentence-bootstrap intervals, to .label/dev/$(LABEL_INTO)/report.txt and report.tsv. Does not call a
# model. After a spaCy variant, LABEL_INTO=merge-spacy grades it; the paired difference from the plain
# merge is LABEL_INTO=merge-spacy LABEL_REPORT_FLAGS="--versus merge"; likewise merge-gemma against merge.
# The report refuses a voter whose tags file a later run has overwritten since the merge.
generate-label-report-dev: build-label
	$(GOLD_BIN) --dir .label/dev report --gold tests/gold/dev.conllu --into $(LABEL_INTO) $(LABEL_REPORT_FLAGS)

generate-label-report-owner: build-label
	$(GOLD_BIN) --dir .label/owner report --gold tests/gold/owner.conllu --into $(LABEL_INTO) $(LABEL_REPORT_FLAGS)

# spaCy's tags of .label/dev and .label/owner, from deslag's tokens, recorded as the run `spacy`:
# tags/spacy.conllu, and a row of runs.tsv with how long it took. Run after generate-label-dev and
# generate-label-owner. Minutes, and nothing in ci.
generate-label-spacy: build-label fetch-spacy
	$(LABEL)/spacy.sh .label/dev
	$(LABEL)/spacy.sh .label/owner

# The baselines (deslag's tagger and the most-common tag, saved as runs), then the perceptron trained
# on the treebank's train set, its confidence tuned on the treebank's dev set, tagging deslag's
# tokens of the dev and owner sets into .train/*.percept.import.conllu, for `deslag-exam score --import`. The
# weights are .train/percept.weights.json. Nothing in ci reads or runs it, and training takes a
# minute or two.
generate-percept: preflight fetch-ewt
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(TRAIN)/run.sh generate

# Five taggers (the perceptron as a replacement and as a hybrid of deslag's readings, the Brill tagger
# from deslag's readings), each on the treebank's train set alone or with the silver batch's train
# split, their cutoffs and passes fitted on its tune split, tagging deslag's dev set, the treebank's dev
# set and the owner set into .train/shapes. Every training file must say it may be trained on. Nothing
# in ci reads or runs it, and it takes minutes.
generate-shapes: preflight fetch-ewt fetch-blobs
	@CARGO_FLAGS="$(CARGO_FLAGS)" $(TRAIN)/run.sh generate-shapes

# Every part under $(SILVER_DIR) put together as the batch SILVER_NAME (YYYY-MM-DD-slug), the merge of each
# part being $(SILVER_MERGE). Sentences whose repository became reserved after the draw, or whose text is a
# gold sentence's, are dropped and counted. The batch is written only when `silver check` passes on it, and
# never over another. The first build is the draft the audit is drawn from, in
# $(SILVER_DRAFT_DIR)/$(SILVER_NAME); the final one adds SILVER_BUILD_FLAGS="--audit $(SILVER_DIR)/audit
# --archive-sha256 SHA", and --noise NAME=FILE for each calibration report, and goes in
# $(SILVER_BATCH_DIR)/$(SILVER_NAME). Does not call a model.
generate-silver-assemble: build-label fetch-blobs
	@[ -n "$(SILVER_NAME)" ] || { echo "SILVER_NAME=YYYY-MM-DD-slug names the batch" >&2; exit 2; }
	@[ -n "$(SILVER_ANNOTATIONS_LICENSE)" ] || { echo "SILVER_ANNOTATIONS_LICENSE is the licence the labels are published under, which the owner chooses; it is MIT unless set" >&2; exit 2; }
	@[ -n "$(SILVER_PART_DIRS)" ] || { echo "no draw under $(SILVER_DIR); run generate-silver-draw first" >&2; exit 1; }
	$(GOLD_BIN) silver build --name $(SILVER_NAME) $(foreach dir,$(SILVER_PART_DIRS),--part $(dir):$(SILVER_MERGE)) \
	    --annotations-license "$(SILVER_ANNOTATIONS_LICENSE)" --out $(SILVER_OUT)/$(SILVER_NAME) $(SILVER_BUILD_FLAGS)

# The silver set, drawn once and dealt into SILVER_PARTS parts, $(SILVER_DIR)/part-01 and on, each a draw of its
# own with the same mix to within a sentence. The sentences of an earlier draw are left out with
# SILVER_DRAW_FLAGS="--per-file 3 --per-repo 12 --exclude-draws FILE". Reads the big tier and does not
# call a model. Until the batch is published, rank and queue leave the parts' repositories out of an
# owner's queue.
generate-silver-draw: build-label fetch-blobs
	$(GOLD_BIN) draw --dir $(SILVER_DIR) --prefix $(SILVER_PREFIX) --parts $(SILVER_PARTS) --mix $(SILVER_MIX) $(SILVER_DRAW_FLAGS)

# One part of the silver draw, PART=NN, labelled by $(LABEL)/silver-part.sh: the voters of
# $(LABEL)/voters.json tag it at once, each in a process of its own (they lock the sample directory and the
# ledger, which a test shows), then spaCy tags it and is recorded as a run. Needs OPENROUTER_API_KEY; MAX_USD
# caps the ledger over every checkout; LABEL_FLAGS reach label.py tag, so LABEL_FLAGS="--limit 1" is a smoke
# run, which never writes the lock of the parts, and --dry-run does not send a request; with either,
# spaCy does not run. A voter that fails is named, and spaCy does not run. Then the person
# running the labelling drives `label.py status --dir $(SILVER_DIR)/part-NN`, the judge step and handoff-run
# for Opus, and `deslag-gold silver build --check-part`.
generate-silver-part: build-label fetch-spacy
	$(LABEL)/silver-part.sh "$(SILVER_DIR)" "$(PART)" "$(MAX_USD)" "$(GOLD_BIN)" $(LABEL_FLAGS)

# The exam's file-import path, run on the treebank's dev set: deslag's tokens go to spaCy, and
# its tags come back as .spacy/ewt-dev.import.conllu, for `deslag-exam score --import`. Nothing in
# ci reads or runs it, and the model takes minutes.
generate-spacy: preflight fetch-ewt fetch-spacy
	@mkdir -p .spacy
	cargo run $(CARGO_FLAGS) --quiet -p deslag-exam -- tokens --gold $(EWT_DEV) --out .spacy/ewt-dev.tokens.conllu
	@$(SPACY)/run.sh tag .spacy/ewt-dev.tokens.conllu .spacy/ewt-dev.import.conllu $(EWT_DEV)

publish-blobs:
	@$(BLOBSTORE)/blobs.sh publish

#!/bin/sh
# ngt for herdr (NEX-195): for each agent pane, counts from ngt's cache
# as pane tokens that herdr's Agent sidebar can show ($ngt, $ngt_ci).
#
# Counts and fixed words only: never a title, a body, a branch or a
# repo name, and never a token. It reads ngt's cache only (no --sync),
# so it spends no GitHub API point; the ngt TUI keeps the cache fresh.
# Every value goes to herdr as an argument, never through a shell.
#
#   ngt-herdr.sh check     the tools it needs are on PATH
#   ngt-herdr.sh refresh   report the counts of every agent pane
set -u

HERDR=${HERDR_BIN_PATH:-herdr}
NGT=${NGT_BIN:-ngt}
SOURCE="plugin:${HERDR_PLUGIN_ID:-ngt}"
# A count that no refresh renews goes away after 30 minutes.
TTL_MS=1800000

say() {
	printf 'ngt-herdr: %s\n' "$*" >&2
}

check() {
	ok=0
	for tool in jq git "$NGT"; do
		if ! command -v "$tool" >/dev/null 2>&1; then
			say "needs $tool on PATH"
			ok=1
		fi
	done
	return "$ok"
}

now_ms() {
	if [ -n "${NGT_HERDR_NOW_MS:-}" ]; then
		printf '%s\n' "$NGT_HERDR_NOW_MS"
	else
		printf '%s000\n' "$(date +%s)"
	fi
}

# owner/name of the folder's `origin` remote, in lower case; nothing
# when the folder has none. The URL is only cut, never run.
repo_of() {
	url=$(git -C "$1" remote get-url origin 2>/dev/null) || return 0
	printf '%s\n' "$url" |
		sed -e 's#/*$##' -e 's#\.git$##' -e 's#^.*[:/]\([^/:]*/[^/:]*\)$#\1#' |
		tr '[:upper:]' '[:lower:]'
}

# The summary and the CI word of one pane, one per line, from ngt's
# JSON. Only numbers and ngt's own words reach the output. A count
# whose source ngt never synced is `?`, never 0.
counts() {
	jq -n -r \
		--arg repo "$1" --arg branch "$2" --argjson now "$3" \
		--slurpfile next "$tmp/next.json" --slurpfile mine "$tmp/mine.json" '
		def ci_word: if . == "success" or . == "failure" or . == "pending" or . == "error"
			then . else "unknown" end;
		def age($ms): if $ms == null then "age unknown"
			else (($now - $ms) / 60000 | floor) as $m
			| if $m < 1 then "now" elif $m < 120 then "\($m)m old"
			  elif $m < 2880 then "\($m / 60 | floor)h old"
			  else "\($m / 1440 | floor)d old" end end;
		([($next[0].meta.sources // [])[] | select(.source == "review_requested")
			| .synced_at_ms] | first) as $asked_at
		| ($mine[0].meta.synced_at_ms) as $mine_at
		| ($next[0].items // [] | map(select(.type == "pr"
			and (.repo // "" | ascii_downcase) == $repo and .lane == "waiting_on_me")) | length) as $waiting
		| ($mine[0].items // [] | map(select((.repo // "" | ascii_downcase) == $repo
			and $branch != "" and .head_ref == $branch)) | first) as $pr
		| (if $asked_at == null or $mine_at == null then null
			else ([$asked_at, $mine_at] | min) end) as $synced
		| (if $mine_at == null then "unknown" elif $pr == null then "none"
			else ($pr.ci | ci_word) end) as $ci
		| ((if $mine_at == null then "PR ? · " elif $pr == null then ""
			else "#\($pr.number | floor) ci \($ci) · " end)
			+ (if $asked_at == null then "?" else "\($waiting)" end)
			+ " to review · \(age($synced))"), $ci'
}

# The folder for the run's lock: the plugin's state folder, else the
# user's runtime folder, else a folder of this user's own (0700) in
# TMPDIR, never a name that other users share.
lock_dir() {
	if [ -n "${HERDR_PLUGIN_STATE_DIR:-}" ]; then
		printf '%s\n' "$HERDR_PLUGIN_STATE_DIR"
	elif [ -n "${XDG_RUNTIME_DIR:-}" ]; then
		printf '%s\n' "$XDG_RUNTIME_DIR"
	else
		dir="${TMPDIR:-/tmp}/ngt-herdr-$(id -u)"
		mkdir -m 700 "$dir" 2>/dev/null
		# Only a real folder that this user owns.
		owned=$(find "$dir" -maxdepth 0 -type d -user "$(id -u)" 2>/dev/null)
		if [ -n "$owned" ] && [ ! -L "$dir" ]; then
			printf '%s\n' "$dir"
		else
			return 1
		fi
	fi
}

# Take the lock, or say that another run has it. A lock is taken over
# only when it is older than 2 minutes and its run has ended.
take_lock() {
	mkdir "$lock" 2>/dev/null && return 0
	old=$(cat "$lock/pid" 2>/dev/null) || old=""
	[ -n "$(find "$lock" -maxdepth 0 -mmin +2 2>/dev/null)" ] || return 1
	if [ -n "$old" ] && kill -0 "$old" 2>/dev/null; then
		return 1
	fi
	rm -rf "$lock"
	mkdir "$lock" 2>/dev/null
}

refresh() {
	check || exit 1
	state=$(lock_dir) || {
		say "no private folder for the lock"
		exit 1
	}
	lock="$state/ngt-herdr.lock"
	take_lock || exit 0
	printf '%s\n' "$$" >"$lock/pid"
	tmp=$(mktemp -d) || exit 1
	trap 'rm -rf "$tmp" "$lock"' EXIT
	trap 'exit 1' INT TERM

	if ! "$HERDR" agent list >"$tmp/agents.json" </dev/null; then
		say "herdr agent list failed"
		exit 1
	fi
	# Every object with a pane ID, wherever herdr puts the list.
	if ! jq -r '[.. | objects | select((.pane_id | type) == "string")]
		| unique_by(.pane_id) | .[]
		| [.pane_id, (.foreground_cwd // .cwd // "")] | @tsv' \
		"$tmp/agents.json" >"$tmp/panes.tsv" </dev/null; then
		say "herdr agent list did not give JSON"
		exit 1
	fi

	# One read of the cache for all panes. A failed read is no data,
	# never a count of 0.
	known=1
	"$NGT" next --json >"$tmp/next.json" 2>/dev/null </dev/null || known=0
	"$NGT" pr list --mine --json >"$tmp/mine.json" 2>/dev/null </dev/null || known=0
	now=$(now_ms)

	# The list comes on fd 3, and every command in the loop reads
	# nothing: none can eat the panes that follow.
	tab=$(printf '\t')
	while IFS="$tab" read -r pane cwd <&3; do
		# A pane ID becomes an argument: one that could read as an
		# option, or holds other characters, is skipped.
		case $pane in
		"" | [!A-Za-z0-9]* | *[!A-Za-z0-9:_.-]*)
			say "skipped a pane whose ID is not letters, digits and :_.-"
			continue
			;;
		esac
		repo=""
		[ -n "$cwd" ] && [ -d "$cwd" ] && repo=$(repo_of "$cwd" </dev/null)
		if [ -z "$repo" ]; then
			"$HERDR" pane report-metadata "$pane" --source "$SOURCE" \
				--clear-token ngt --clear-token ngt_ci >/dev/null </dev/null ||
				say "cannot clear the counts of pane $pane"
			continue
		fi
		if [ "$known" = 1 ]; then
			branch=$(git -C "$cwd" symbolic-ref --short -q HEAD 2>/dev/null </dev/null) || branch=""
			out=$(counts "$repo" "$branch" "$now" </dev/null) || out=""
		else
			out=""
		fi
		summary=$(printf '%s\n' "$out" | sed -n 1p)
		ci=$(printf '%s\n' "$out" | sed -n 2p)
		if [ -z "$summary" ]; then
			summary="no data from ngt"
			ci="unknown"
		fi
		"$HERDR" pane report-metadata "$pane" --source "$SOURCE" \
			--token "ngt=$summary" --token "ngt_ci=$ci" --ttl-ms "$TTL_MS" >/dev/null </dev/null ||
			say "cannot report the counts of pane $pane"
	done 3<"$tmp/panes.tsv"
}

case ${1:-refresh} in
check) check ;;
refresh) refresh ;;
*)
	say "usage: ngt-herdr.sh [check|refresh]"
	exit 2
	;;
esac

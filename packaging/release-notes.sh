#!/bin/sh
# Prints the CHANGELOG.md section of a release, as the body of its GitHub release.
#
# CHANGELOG.md is hard-wrapped, because it is read in a terminal and the application's own changelog
# pane joins the lines itself. GitHub shows every line break of a release body, so a body cut from
# the file as it is would break each paragraph and each list item in the middle of a sentence. This
# prints the section with every paragraph and every list item (nested ones too) joined into one
# line, and nothing else changed: headings, blank lines, nested bullets, tables, quotes and fenced
# blocks keep their lines, and a line that ends in two spaces or a backslash, a hard break, ends the
# line it is joined to. Leading and trailing blank lines of the section are dropped.
#
# The section is the one under `## [VERSION]`, up to the next `## [` heading, or up to a link
# reference definition (`[0.4.0]: https://...`) below the oldest section. A missing or an empty
# section is an error, exit status 1, with a line on stderr: a release with no notes must not be
# published. `Unreleased` is a version here like another.
#
# Usage: packaging/release-notes.sh VERSION [CHANGELOG]
#   VERSION    1.1.0, or v1.1.0
#   CHANGELOG  the file; CHANGELOG.md at the root of the repository when omitted
#
# POSIX sh and POSIX awk only: release.yml runs it on the runner's own awk, and
# packaging/test-release-notes.sh runs it under every awk it finds (gawk, mawk, busybox). The
# environment variable AWK names the awk to use, `awk` by default. No bracket class, no interval
# expression, nothing mawk 1.3.3 or busybox lacks. Lines may end in CR LF.
set -eu

usage() {
    echo "usage: release-notes.sh VERSION [CHANGELOG]" >&2
    exit 2
}

[ $# -ge 1 ] && [ $# -le 2 ] || usage
version=${1#v}
[ -n "$version" ] || usage
changelog=${2:-$(cd "$(dirname "$0")/.." && pwd)/CHANGELOG.md}
[ -f "$changelog" ] || {
    echo "release-notes.sh: no such file: $changelog" >&2
    exit 1
}

# AWK may be two words, `busybox awk` or `gawk --posix`: the expansion is split on purpose.
# shellcheck disable=SC2086
${AWK:-awk} -v ver="$version" '
# Prints s, with the blank lines held back before it; blank lines at the start are dropped.
function out(s) {
    if (s == "") {
        if (printed) pending++
        return
    }
    while (pending > 0) {
        print ""
        pending--
    }
    print s
    printed = 1
}
# The block being joined (a paragraph, or a list item and what continues it), printed.
function flush() {
    if (have) {
        out(buf)
        buf = ""
        have = 0
    }
}
BEGIN { found = 0; fence = ""; have = 0; printed = 0; pending = 0; hard = 0 }
{
    line = $0
    sub(/\r$/, "", line)
}
# Inside a fenced block every line is kept as it is, up to the line that closes it.
fence != "" {
    if (found) out(line)
    if (index(line, fence) > 0 && line ~ /^[ \t]*(```|~~~)/) fence = ""
    next
}
line ~ /^[ \t]*(```|~~~)/ {
    if (found) {
        flush()
        out(line)
    }
    fence = (line ~ /^[ \t]*```/) ? "```" : "~~~"
    next
}
line ~ /^## \[/ {
    if (found) exit
    if (index(line, "## [" ver "]") == 1) found = 1
    next
}
!found { next }
# A link reference definition below the oldest section belongs to no section.
line ~ /^\[[^]]*\]: / { exit }
line ~ /^[ \t]*$/ {
    flush()
    hard = 0
    out("")
    next
}
# A heading is one to six hashes and a blank: "#668" at the start of a wrapped line is text.
line ~ /^##?#?#?#?#?([ \t]|$)/ || line ~ /^[ \t]*(---+|\*\*\*+|___+)[ \t]*$/ {
    flush()
    out(line)
    next
}
# A list item starts a block of its own, whatever its depth.
line ~ /^[ \t]*([-*+]|[0-9][0-9]*[.)])([ \t]+|$)/ {
    flush()
    buf = line
    have = 1
    hard = (line ~ /(  |\\)$/)
    next
}
# Table rows and quotes stay as they are.
line ~ /^[ \t]*[|>]/ {
    flush()
    out(line)
    next
}
{
    if (have && !hard) {
        sub(/[ \t]+$/, "", buf)
        t = line
        sub(/^[ \t]+/, "", t)
        buf = buf " " t
    } else {
        flush()
        buf = line
        have = 1
    }
    hard = (line ~ /(  |\\)$/)
}
END {
    flush()
    if (!found) {
        print "release-notes.sh: no \"## [" ver "]\" section in the changelog" | "cat 1>&2"
        exit 1
    }
    if (!printed) {
        print "release-notes.sh: the \"## [" ver "]\" section of the changelog is empty" | "cat 1>&2"
        exit 1
    }
}
' "$changelog"

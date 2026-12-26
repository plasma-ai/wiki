#!/usr/bin/env bash
set -Eeuo pipefail

# git reads a driver's exit from 1 to 128 as a conflict. A failed command,
# such as a write to a read-only destination, must stop the merge.
trap 'exit 255' ERR

# Merge a wiki index in three parts. The driver selects the generated
# frontmatter fields and supplies the boundary line numbers for each side.
# Git merges authored fields (including the title) and the prose below ***.
# Merge the intervening links by target. On a clean merge, `wiki _merge`
# updates the heading and row order from the result.

OURS="$1"
BASE="$2"
THEIRS="$3"
MARKER_SIZE="$4"

# Keep awk byte-oriented so undecodable prose merges verbatim.
export LC_ALL=C
BOM=$'\xef\xbb\xbf'

merge_region() {
    local RESULT="$4"
    # merge-file counts conflicts up to 127, and a conflict always writes
    # markers. The shell's 126 and 127 when git cannot run leave the
    # redirection empty, with no region to recombine.
    REGION_EXIT=0
    git -c safe.bareRepository=explicit merge-file --marker-size="$MARKER_SIZE" -p -L ours -L base -L theirs \
        "$1" "$2" "$3" >"$RESULT" || REGION_EXIT=$?
    if [[ "$REGION_EXIT" -gt 128 ]]; then
        exit "$REGION_EXIT"
    fi
    if [[ "$REGION_EXIT" -eq 128 ]] || [[ "$REGION_EXIT" -ne 0 && ! -s "$RESULT" ]]; then
        exit 255
    fi
}

# The driver checks all three inputs for NULs, then supplies the line
# numbers of the closing fence and the delimiter, zero when absent. Use
# the same boundaries as update even for Unicode space around a fence.
split_index() {
    local FILE="$1"
    local PREFIX="$WORK/$2"
    local FM_END="$3"
    local SEP_LINE="$4"
    : >"${PREFIX}_fm"
    : >"${PREFIX}_links"
    : >"${PREFIX}_separator"
    if [[ "$SEP_LINE" -eq 0 ]]; then
        cp "$FILE" "${PREFIX}_below"
        return
    fi
    PREFIX="$PREFIX" awk -v fm="$FM_END" -v sep="$SEP_LINE" -v bom="$BOM" '
        BEGIN {
            block = ENVIRON["PREFIX"] "_fm"
            links = ENVIRON["PREFIX"] "_links"
            separator = ENVIRON["PREFIX"] "_separator"
        }
        NR <= fm {
            if (NR == 1) sub("^(" bom ")*", "")
            print > block
            next
        }
        NR < sep { print > links; next }
        { print > separator; exit }
    ' "$FILE"
    # Keep the exact prose bytes, including a missing final newline.
    tail -n +"$((SEP_LINE + 1))" "$FILE" >"${PREFIX}_below"
}

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

split_index "$OURS" ours "$5" "$6"
split_index "$BASE" base "$7" "$8"
split_index "$THEIRS" theirs "$9" "${10}"
ROW_SPACE="${11}"
shift 11

# ------ whole-file conflict on a lost separator
# A missing *** makes generated rows indistinguishable from authored prose.
# Use an empty base to leave only lines shared by both sides outside the
# conflict, then put a repair hint above the first marker.
for SIDE in ours theirs; do
    if [[ ! -s "$WORK/${SIDE}_separator" ]] \
        && [[ -s "$WORK/base_separator" || -s "$WORK/ours_separator" || -s "$WORK/theirs_separator" ]]; then
        merge_region "$OURS" /dev/null "$THEIRS" "$WORK/result_conflict"
        HINT='<!-- index *** separator missing on one side: place or'
        HINT+=' restore the *** line between the rows and the prose,'
        HINT+=' redo the merge, and delete this line when resolving -->'
        MARKER=$(printf '%*s' "$MARKER_SIZE" '' | tr ' ' '<')
        # Against an empty base, a truncated side reads as unchanged.
        # Show the empty side explicitly so the deletion needs a decision.
        if [[ "$REGION_EXIT" -eq 0 ]]; then
            {
                printf '%s ours\n' "$MARKER"
                awk '{ print }' "$OURS"
                printf '%s\n' "${MARKER//</=}"
                awk '{ print }' "$THEIRS"
                printf '%s theirs\n' "${MARKER//</>}"
            } >"$WORK/result_conflict"
        fi
        # the hint and marker travel through the environment so awk
        # never mangles them
        HINT="$HINT" MARKER="$MARKER" awk '
            !done && index($0, ENVIRON["MARKER"]) == 1 {
                print ENVIRON["HINT"]
                done = 1
            }
            { print }
        ' "$WORK/result_conflict" >"$OURS"
        exit 1
    fi
done

# ------ guard frontmatter
# a side with no detectable frontmatter (formatter-mangled or unclosed) must
# not read as a deletion of the whole block -- treat its whole above-***
# region as unchanged from base, so the other side's frontmatter survives
# and the side's residual frontmatter bytes never leak through its links
for SIDE in ours theirs; do
    if [[ ! -s "$WORK/${SIDE}_fm" && -s "$WORK/base_fm" ]]; then
        cp "$WORK/base_fm" "$WORK/${SIDE}_fm"
        cp "$WORK/base_links" "$WORK/${SIDE}_links"
        cp "$WORK/base_separator" "$WORK/${SIDE}_separator"
    fi
done

# ------ normalize regenerated keys
# The frontmatter reader skips leading byte order marks on every line.
# Match the same text, but emit the original lines, including comments.
FIELD_START="^($BOM)*"

# The driver has resolved the stamps on our side. Copy each generated
# field from ours to all three inputs so Git sees only authored changes.
for KEY in "$@"; do
    # Copy the whole value, including indented block scalar lines. For a
    # plain value keep comments and blank lines only between value lines.
    # Leave trailing comments and separators in place, including their CRs.
    # `name :` starts a field, while `name:core` is plain text.
    # A file carries arbitrarily long values without interpreting escapes.
    awk -v key="$KEY" -v prefix="$FIELD_START" '
        BEGIN {
            header = "^" key "[[:blank:]]*:[[:blank:]]*" \
                "([&!][^[:blank:]]*[[:blank:]]+)*[|>]"
        }
        { field = $0; sub(prefix, "", field) }
        found && field ~ /^[[:space:]]*$/ { pending = pending $0 "\n"; next }
        found && !block && field ~ /^[[:space:]]*#/ { pending = pending $0 "\n"; next }
        found && field ~ /^[[:space:]]/ {
            printf "%s", pending
            pending = ""
            print
            next
        }
        found { exit }
        field ~ "^" key "[[:blank:]]*:([[:blank:]\r]|$)" {
            block = (field ~ header)
            print
            found = 1
        }
    ' "$WORK/ours_fm" >"$WORK/extent"
    # 0/1 flags for awk -v, whose truth test is numeric -- any non-empty
    # string, "false" included, would read as true
    HAVE_EXTENT=0
    [[ -s "$WORK/extent" ]] && HAVE_EXTENT=1
    for SIDE in base theirs; do
        FM="$WORK/${SIDE}_fm"
        # Replace or remove an existing field. Insert a missing name after
        # the opening fence and missing stamps before the closing fence.
        # Pass the path through the environment so awk preserves backslashes.
        EXTENT="$WORK/extent" awk -v key="$KEY" -v have_extent="$HAVE_EXTENT" -v prefix="$FIELD_START" '
            BEGIN {
                header = "^" key "[[:blank:]]*:[[:blank:]]*" \
                    "([&!][^[:blank:]]*[[:blank:]]+)*[|>]"
            }
            { field = $0; sub(prefix, "", field) }
            # Locate the key and the closing fence on the first pass.
            NR == FNR {
                if (field ~ "^" key "[[:blank:]]*:([[:blank:]\r]|$)") has_key = 1
                last = FNR
                next
            }
            skipping && field ~ /^[[:space:]]*$/ { pending = pending $0 "\n"; next }
            skipping && !block && field ~ /^[[:space:]]*#/ { pending = pending $0 "\n"; next }
            skipping && field ~ /^[[:space:]]/ {
                pending = ""
                next
            }
            skipping {
                printf "%s", pending
                pending = ""
                skipping = 0
            }
            FNR == 1 && key == "name" && have_extent && !has_key {
                print
                while ((getline line < ENVIRON["EXTENT"]) > 0) print line
                close(ENVIRON["EXTENT"])
                next
            }
            FNR == last && key != "name" && have_extent && !has_key {
                while ((getline line < ENVIRON["EXTENT"]) > 0) print line
                close(ENVIRON["EXTENT"])
            }
            field ~ "^" key "[[:blank:]]*:([[:blank:]\r]|$)" {
                block = (field ~ header)
                while ((getline line < ENVIRON["EXTENT"]) > 0) print line
                close(ENVIRON["EXTENT"])
                skipping = 1
                next
            }
            { print }
            END { printf "%s", pending }
        ' "$FM" "$FM" >"$FM.new"
        mv "$FM.new" "$FM"
    done
done

# ------ merge the three regions
# frontmatter: three-way merge of the authored keys (may produce conflicts)
merge_region "$WORK/ours_fm" "$WORK/base_fm" "$WORK/theirs_fm" "$WORK/result_fm"
MERGE_EXIT=$REGION_EXIT

# Preserve our layout and group each link with its description lines.
# Recognize whole rows, repairing escaped brackets and underscores only
# inside the link. A link at the start of a continuation stays with its row.
if [[ -s "$WORK/ours_separator" ]]; then
    # Use our text unless only theirs changed. Compare repaired rows so a
    # formatter escape alone cannot replace an authored description.
    # Append their additions before ***. A deletion wins over an unchanged
    # row unless the deleting side has unreadable links that could hide it.
    ROW_SPACE="$ROW_SPACE" awk '
        # The index reader supplies its whitespace characters, including
        # those outside the C locale. Strip only for matching the row.
        BEGIN {
            leading = "^(" ENVIRON["ROW_SPACE"] ")+"
            trailing = "(" ENVIRON["ROW_SPACE"] ")+$"
        }
        function stripped(s) {
            sub(leading, "", s)
            sub(trailing, "", s)
            return s
        }
        # a backslash in the description is authored, so stop at the
        # closing bracket before its colon, even when that bracket is escaped
        function unescape(s,   out, c, i) {
            out = ""
            for (i = 1; i <= length(s); i++) {
                c = substr(s, i, 1)
                if (c == "\\" && i < length(s) && index("[]_", substr(s, i + 1, 1)))
                    c = substr(s, ++i, 1)
                if (c == "]" && substr(s, i + 1, 1) == ":")
                    return out c substr(s, i + 1)
                out = out c
            }
            return out
        }
        # a line read as one link row whole once stripped -- its escapes
        # undone when it opens on \[, as the damage shape does -- else ""
        function rowline(s) {
            if (s !~ /^\[\[.+\|.+\]\](:.*)?$/ && substr(s, 1, 2) == "\\[") s = unescape(s)
            return (s ~ /^\[\[.+\|.+\]\](:.*)?$/) ? s : ""
        }
        # the [[target key of a line that is one link row whole, else ""
        function rowkey(s) {
            s = rowline(s)
            sub(/\|.*$/, "", s)
            return s
        }
        # a row block with a row line in the damage shape written back as
        # rowline reads it, its leading and trailing bytes kept
        function repair(s,   cut, line, bare) {
            cut = index(s, "\n")
            line = substr(s, 1, cut - 1)
            bare = stripped(line)
            if (bare !~ /^\[\[.+\|.+\]\](:.*)?$/ && rowline(bare) != "") line = unescape(line)
            return line substr(s, cut)
        }
        # a row block without its trailing blank lines (CRLF and
        # whitespace-only ones included): the text a side edited, whatever
        # separated the rows on that side
        function body(s) {
            while (s ~ /\r?\n[[:blank:]]*\r?\n$/) sub(/[[:blank:]]*\r?\n$/, "", s)
            return s
        }
        # wiki update converts CRLF to LF. Compare the two alike without
        # changing the text to be printed. Ignore new description escapes
        # only when the link itself gained escapes since base, and match
        # every authored backslash.
        function same(side, base,   repaired, repaired_base, i, j, c) {
            side = body(side)
            base = body(base)
            gsub(/\r\n/, "\n", side)
            gsub(/\r\n/, "\n", base)
            repaired = repair(side)
            repaired_base = repair(base)
            if (repaired == repaired_base) return 1
            if (repaired == side || repaired_base != base) return 0
            for (i = j = 1; i <= length(base); i++) {
                c = substr(base, i, 1)
                if (index("[]_", c) && substr(repaired, j, 1) == "\\") j++
                if (substr(repaired, j++, 1) != c) return 0
            }
            return j > length(repaired)
        }
        function flush() {
            if (row == "") return
            # theirs deleted a row ours left alone: drop it
            if (((1, row) in text) && !((2, row) in text) && !damaged[2] \
                && same(held, text[1, row])) {
                row = ""
                held = ""
                return
            }
            if (((2, row) in text) && ((1, row) in text) \
                && same(held, text[1, row]) && !same(text[2, row], text[1, row]))
                printf "%s%s", body(repair(text[2, row])), substr(held, length(body(held)) + 1)
            else
                printf "%s", held
            row = ""
            held = ""
        }
        # the parts are the input files in order: an empty base (add/add)
        # yields no record, so the file name, not the record count, says
        # which part a line belongs to
        {
            part = (FILENAME == ARGV[3]) ? 3 : (FILENAME == ARGV[2]) ? 2 : 1
            bare = stripped($0)
            candidate = rowkey(bare)
            if (bare ~ /^\\\[\\?\[/ && candidate == "") damaged[part] = 1
        }
        FNR == 1 { key = "" }
        part < 3 {
            if (candidate != "") {
                key = candidate
                if (part == 2 && !((2, key) in text)) order[++count] = key
            }
            if (key != "") text[part, key] = text[part, key] $0 "\n"
            next
        }
        candidate != "" {
            flush()
            row = candidate
            ours[row] = 1
            held = $0 "\n"
            next
        }
        row != "" { held = held $0 "\n"; next }
        { print }
        END {
            flush()
            for (i = 1; i <= count; i++) {
                k = order[i]
                if (k in ours) continue
                # ours deleted a row theirs left alone: keep it out
                if (((1, k) in text) && !damaged[3] && same(text[2, k], text[1, k])) continue
                printf "%s", repair(text[2, k])
            }
        }
    ' "$WORK/base_links" "$WORK/theirs_links" "$WORK/ours_links" >"$WORK/result_links"
else
    # ours lost its closing *** (an empty above region): nothing anchors
    # an insertion, so take ours as-is
    cp "$WORK/ours_links" "$WORK/result_links"
fi

# below ***: three-way merge (may produce conflict markers)
merge_region "$WORK/ours_below" "$WORK/base_below" "$WORK/theirs_below" "$WORK/result_below"
[[ "$REGION_EXIT" -ne 0 ]] && MERGE_EXIT=$REGION_EXIT

# an add/add body conflict (empty base) is sibling branches authoring the
# same new directory's index concurrently: plant the convention hint above
# the markers (removed on hand-resolution; renders invisibly if left behind)
if [[ "$REGION_EXIT" -ne 0 && ! -s "$BASE" ]]; then
    HINT='<!-- add/add index conflict: sibling branches authored this'
    HINT+=' body concurrently; leave new-directory index bodies empty'
    HINT+=' until the branches have merged, and delete this line when'
    HINT+=' resolving -->'
    MARKER=$(printf '%*s' "$MARKER_SIZE" '' | tr ' ' '<')
    # the hint and marker travel through the environment so awk
    # never mangles them
    HINT="$HINT" MARKER="$MARKER" awk '
        !done && index($0, ENVIRON["MARKER"]) == 1 {
            print ENVIRON["HINT"]
            done = 1
        }
        { print }
    ' "$WORK/result_below" >"$WORK/result_below.new"
    mv "$WORK/result_below.new" "$WORK/result_below"
fi

# ------ recombine
cat "$WORK/result_fm" "$WORK/result_links" "$WORK/ours_separator" "$WORK/result_below" >"$OURS"

exit "$MERGE_EXIT"

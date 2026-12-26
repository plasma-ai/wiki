#!/bin/sh
# Run in a fresh directory with the installed executable and the source skills.
set -eu

wiki=$1
skills=$2
project=$(mktemp -d)
cd "$project"
export HOME="$project"

WIKI_TRACE="$project/trace" "$wiki" --version
# Only a wheel built from a Git checkout carries the expected revision.
if [ "$#" -eq 3 ]; then
    build=$(python3 -c 'import json; print(json.load(open("trace"))["build"])')
    if [ "$build" != "$3" ]; then
        echo "::error::build id is '$build', expected $3"
        exit 1
    fi
fi

status=0
"$wiki" install --project --link 2>error || status=$?
test "$status" -eq 2
grep -F 'this binary has no development checkout' error
test ! -e .claude
test ! -e .agents
"$wiki" install --project
diff -r "$skills" .claude/skills
diff -r "$skills" .agents/skills

# Exercise SQLite on both sides of an edit with the packaged binary.
"$wiki" init Wildlife
cd wiki
printf '# Ocean\n\nA walrus lives in the Arctic.\n' >ocean.md
"$wiki" update
snapshot=$("$wiki" update --snapshot)
printf '# Ocean\n\nA seal swims nearby.\n' >ocean.md
"$wiki" update
"$wiki" search seal --unit passage --json >"$project/live.json"
"$wiki" search walrus --snapshot "$snapshot" --json >"$project/saved.json"
grep -F 'A seal swims nearby.' "$project/live.json"
grep -F 'A walrus lives in the Arctic.' "$project/saved.json"

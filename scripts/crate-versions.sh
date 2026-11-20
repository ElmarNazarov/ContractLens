#!/bin/sh
# Print the newest published version of each crate (used when bumping dependencies).
for c in "$@"; do cargo search --limit 1 "$c" 2>/dev/null | grep "^$c =" ; done

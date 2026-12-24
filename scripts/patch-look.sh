#!/bin/bash
# Looks whether Fedora has security fixes for the newest halOS. If so, prints what the Patch workflow
# goes on with, and writes a folder with what the Release workflow needs: about, and notes.md.
# Usage: scripts/patch-look.sh <new folder>     Needs Podman, GH_TOKEN and GITHUB_REPOSITORY.
set -euo pipefail
out="${1:?usage: scripts/patch-look.sh <new folder>}"
last="$(gh api "repos/$GITHUB_REPOSITORY/releases/latest" --jq .tag_name)"
from="${last#v}"
[[ "$from" =~ ^[0-9]+\.[0-9]+\.[0-9]+(\.[0-9]+)?$ ]] || { echo "$last is no version." >&2; exit 1; }
commit="$(gh api "repos/$GITHUB_REPOSITORY/commits/$last" --jq .sha)"
gh api "repos/$GITHUB_REPOSITORY/contents/image/Patch.containerfile?ref=$commit" > /dev/null 2>&1 \
  || { echo "$from is from before security patches." >&2; exit 0; }
IFS=. read -r a b c n <<< "$from"
version="$a.$b.$c.$((${n:-0} + 1))"

found="$(mktemp)"; trap 'rm -f "$found"' EXIT
# shellcheck disable=SC2024 # The file is this user's.
sudo podman run --rm "ghcr.io/n4berius/halos:$from" dnf -q --refresh advisory info --security --updates --json > "$found"
count="$(jq length "$found")"
echo "Fedora has $count security notices for $from." >&2
[ "$count" != 0 ] || exit 0

mkdir "$out"
printf '%s\n' "commit=$commit" "version=$version" "from=$from" > "$out/about"
{
  echo "Fedora's security fixes for halOS $a.$b.$c. halOS itself stays as it is. A machine with an older version gets [what is new in $a.$b.$c](https://github.com/$GITHUB_REPOSITORY/releases/tag/v$a.$b.$c) too."
  echo
  # The title is a list of packages with their versions. The CVE numbers are in the references.
  jq -r '
    def rank: {"Critical": 0, "Important": 1, "Moderate": 2, "Low": 3}[.] // 4;
    unique_by(.Name) | sort_by((.Severity | rank), .Title) | .[]
    | ([.Title | splits("[ ,]+") | select(test("\\.fc[0-9]+$")) | sub("-[^-]+-[^-]+$"; "")] | unique | join(", ")) as $names
    | ([.references[]? | (.Title + " " + .Id) | scan("CVE-[0-9]+-[0-9]+")] | unique) as $cves
    | "- **\(if $names == "" then .Title else $names end)**"
      + (if (.Severity | rank) < 4 then " (\(.Severity | ascii_downcase))" else "" end)
      + (if ($cves | length) > 0 then ": " + ($cves[:6] | join(", ")) + (if ($cves | length) > 6 then " and \(($cves | length) - 6) more" else "" end) else "" end)
      + ". [Fedora'"'"'s notice](https://bodhi.fedoraproject.org/updates/\(.Name))"' "$found"
} > "$out/notes.md"
printf '%s\n' "from=$from" "patch=$version" "commit=$commit"

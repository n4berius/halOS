#!/bin/bash
# Looks whether Fedora has security fixes for the newest halOS. If so, prints what the Patch workflow
# goes on with, and writes a folder with what the Release workflow needs: about, and notes.md.
# Usage: scripts/patch-look.sh <new folder>     Needs Podman, Skopeo, GH_TOKEN, GITHUB_REPOSITORY and GITHUB_SHA.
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

found="$(mktemp)"; sig="$(mktemp -d)"; trap 'rm -rf "$found" "$sig"' EXIT
# A patch is built only on what halOS's maker approved as this version: the tag could name anything
# by now. From here on it is named by its digest.
image=ghcr.io/n4berius/halos
digest="$(skopeo inspect --format '{{.Digest}}' "docker://$image:$from")"
[[ "$digest" =~ ^sha256:[0-9a-f]{64}$ ]] || { echo "There is no image of $from." >&2; exit 1; }
skopeo copy -q --preserve-digests "docker://$image:${digest/:/-}.sig" "oci:$sig/signature:signature" >&2
python3 -I signing/approval.py verify "$from" "$digest" "$sig/signature" >&2
# The git tag could have moved too. The image says which commit it was built from. One from before
# it said so must at least be of main.
built="$(skopeo inspect --config "docker://$image@$digest" | jq -r '.config.Labels["org.opencontainers.image.revision"] // empty')"
if [ -n "$built" ]; then
  [ "$built" = "$commit" ] || { echo "The tag $last names $commit, but $from was built from $built." >&2; exit 1; }
else
  since="$(gh api "repos/$GITHUB_REPOSITORY/compare/$commit...$GITHUB_SHA" --jq .status)"
  [[ "$since" = ahead || "$since" = identical ]] || { echo "The tag $last names $commit, which isn't part of main." >&2; exit 1; }
fi
# shellcheck disable=SC2024 # The file is this user's.
sudo podman run --rm "$image@$digest" dnf -q --refresh advisory info --security --updates --json > "$found"
count="$(jq length "$found")"
echo "Fedora has $count security notices for $from." >&2
[ "$count" != 0 ] || exit 0

mkdir "$out"
printf '%s\n' "commit=$commit" "version=$version" "from=$from" "base=$digest" > "$out/about"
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
printf '%s\n' "from=$from" "patch=$version" "commit=$commit" "base=$digest"

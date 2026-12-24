#!/bin/bash
# Stops a workflow if the GitHub environment "release", which holds the key, isn't protected: a person
# has to approve each use, admins can't skip that, and only main may use it. Needs GH_REPO and GH_TOKEN.
set -euo pipefail
if ! e="$(gh api "repos/$GH_REPO/environments/release" 2> /dev/null)"; then
  echo "The environment \"release\" isn't there yet. signing/README.md says how to make it."; exit 1
fi
bad=0
rule() { jq -e "$2" <<< "$e" > /dev/null || { echo "The environment \"release\" isn't protected enough: $1."; bad=1; }; }
rule 'turn on "Required reviewers", with yourself' \
  '[.protection_rules[]? | select(.type == "required_reviewers") | .reviewers[]?] | length > 0'
rule 'turn off "Allow administrators to bypass configured protection rules"' '.can_admins_bypass == false'
rule 'choose "Selected branches and tags" and add main' '.deployment_branch_policy.custom_branch_policies == true'
if [ "$bad" = 0 ]; then
  gh api "repos/$GH_REPO/environments/release/deployment-branch-policies" \
    --jq '[.branch_policies[] | (.type // "branch") + " " + .name] | join(", ")' > /tmp/branches
  [ "$(cat /tmp/branches)" = "branch main" ] || { echo "Only the branch main may use the key, but it is: $(cat /tmp/branches)."; bad=1; }
fi
exit "$bad"

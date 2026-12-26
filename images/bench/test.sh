#!/bin/sh
# Tries the container as halOS runs it: locked, without a network, with the authors' own files.
set -eu
image=$1
data=$(mktemp -d)
get() { curl -sfL -o "$data/$1" "$2"; }
get aime.jsonl https://huggingface.co/datasets/math-ai/aime26/resolve/79037aebdb6580008fb960d17cb21fd3099083e3/aime2026.jsonl
get ifeval.jsonl https://huggingface.co/datasets/google/IFEval/resolve/966cd89545d6b6acfd7638bc708b98261ca58e84/ifeval_input_data.jsonl
get mmlu-pro.parquet https://huggingface.co/datasets/TIGER-Lab/MMLU-Pro/resolve/b189ec765aa7ed75c8acfea42df31fdae71f97be/data/test-00000-of-00001.parquet
get gpqa.csv https://openaipublic.blob.core.windows.net/simple-evals/gpqa_diamond.csv
get code.parquet https://huggingface.co/datasets/bigcode/bigcodebench/resolve/b74c0d0bf70d2c0bc459be537895cca163007f1a/data/v0.1.2-00000-of-00001.parquet
bfcl=https://raw.githubusercontent.com/ShishirPatil/gorilla/dac44e7ac9db5ff26a01ab0c1ec5de5a1e703b7a/berkeley-function-call-leaderboard/bfcl_eval/data
mkdir -p "$data/bfcl/possible_answer"
for c in simple_python multiple parallel parallel_multiple irrelevance; do get "bfcl/BFCL_v4_$c.json" "$bfcl/BFCL_v4_$c.json"; done
for c in simple_python multiple parallel parallel_multiple; do get "bfcl/possible_answer/BFCL_v4_$c.json" "$bfcl/possible_answer/BFCL_v4_$c.json"; done
chmod -R a+rX "$data"
run() { docker run --rm -i --network=none --read-only --tmpfs=/tmp --cap-drop=all -v "$data:/data:ro" "$image" "$@"; }
for t in mmlu-pro gpqa aime ifeval code bfcl; do
  id=$(run prepare "$t" --data=/data --count=2 | tee /tmp/questions | head -1 | jq -r .id)
  [ "$(wc -l < /tmp/questions)" = 2 ]
  # A wrong answer must be scored, not crash.
  echo "{\"id\":\"$id\",\"text\":\"no\",\"calls\":[]}" | run score "$t" --data=/data | jq -e '.ok == false or .program != null or $t == "bfcl"' --arg t "$t" > /dev/null
  echo "$t works"
done

#!/usr/bin/env python3
"""The questions and the scoring of halOS's Benchmarks page. halOS runs this in a container
without a network and talks to the model itself. The prompts and the scoring are those of Inspect
Evals; nothing of them is written again here.

  bench.py prepare TEST --data DIR [--count N]    prints one question per line
  bench.py score TEST --data DIR < answers        prints one result per line

For coding, `score` can't say whether an answer is right: it prints the program that decides, which
halOS runs in another locked container. The answer is right when that program ends without error.
"""

import argparse
import asyncio
import csv
import json
import random
import sys
from importlib import import_module
from pathlib import Path

from inspect_ai.dataset import MemoryDataset
from inspect_ai.model import ChatMessageUser, ModelName, ModelOutput
from inspect_ai.scorer import CORRECT, Target
from inspect_ai.solver import TaskState
from inspect_ai.tool import ToolCall

SEED = 3  # The same questions for every model, so that their scores can be compared.
BFCL = ["simple_python", "multiple", "parallel", "parallel_multiple", "irrelevance"]


def lines(path):
    return [json.loads(x) for x in path.read_text().splitlines() if x.strip()]


def parquet(path):
    import pyarrow.parquet

    return pyarrow.parquet.read_table(path).to_pylist()


def rows(path, to_sample):
    """What Inspect's loaders do, from a file that halOS downloaded."""
    if path.suffix == ".parquet":
        raw = parquet(path)
    elif path.suffix == ".csv":
        with path.open(newline="", encoding="utf-8") as f:
            raw = list(csv.DictReader(f))
    else:
        raw = lines(path)
    return MemoryDataset([to_sample(r) for r in raw])


def load(test, data):
    """(samples, solvers, scorer) of one test."""
    if test == "mmlu-pro":
        m = import_module("inspect_evals.mmlu_pro.mmlu_pro")

        m.hf_dataset = lambda **kw: rows(data / "mmlu-pro.parquet", kw["sample_fields"])
        task = m.mmlu_pro(shuffle=False)
    elif test == "gpqa":
        m = import_module("inspect_evals.gpqa.gpqa")

        m.download = lambda *a, **kw: None
        m.load_csv_dataset = lambda *a, **kw: rows(data / "gpqa.csv", kw["sample_fields"])
        task = m.gpqa_diamond()
    elif test == "aime":
        m = import_module("inspect_evals.aime2026.aime2026")

        m.hf_dataset = lambda **kw: rows(data / "aime.jsonl", kw["sample_fields"])
        task = m.aime2026()
    elif test == "ifeval":
        m = import_module("inspect_evals.ifeval.ifeval")

        m.hf_dataset = lambda **kw: rows(data / "ifeval.jsonl", kw["sample_fields"])
        task = m.ifeval()
    elif test == "bfcl":
        from inspect_evals.bfcl.bfcl import bfcl_scorer, bfcl_solver, single_turn_record_to_sample
        from inspect_evals.bfcl.data import load_records_by_category

        samples = [
            single_turn_record_to_sample(r)
            for category in BFCL
            for r in load_records_by_category(category, data / "bfcl").values()
        ]
        return samples, [bfcl_solver()], bfcl_scorer()
    elif test == "code":
        from inspect_evals.bigcodebench.bigcodebench import get_record_to_sample

        samples = list(rows(data / "code.parquet", get_record_to_sample()))
        return samples, [], None
    else:
        raise SystemExit(f"there is no test called {test}")
    solver = task.solver if isinstance(task.solver, list) else [task.solver]
    scorer = task.scorer[0] if isinstance(task.scorer, list) else task.scorer
    return list(task.dataset), solver, scorer


def state_of(sample):
    text = sample.input
    messages = [ChatMessageUser(content=text)] if isinstance(text, str) else list(text)
    state = TaskState(
        model=ModelName("halos/model"),
        sample_id=sample.id,
        epoch=1,
        input=text,
        messages=messages,
        choices=sample.choices,
        target=Target(sample.target),
        metadata=dict(sample.metadata or {}),
    )
    return state


class Asked(Exception):
    """The solver reached the point where the model is asked."""


async def question(sample, solvers):
    """What Inspect would send to the model for this sample."""
    state = state_of(sample)

    async def ask(state, *a, **kw):
        raise Asked

    async def done(state, *a, **kw):
        return state

    try:
        for solve in solvers:
            state = await solve(state, ask)
    except Asked:
        pass
    out = {"id": str(sample.id), "messages": [{"role": m.role, "content": m.text} for m in state.messages]}
    if state.tools:
        out["tools"] = [
            {
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters.model_dump(exclude_none=True),
                },
            }
            for t in state.tools
        ]
    return out


def arguments(text):
    try:
        value = json.loads(text or "{}")
        return value if isinstance(value, dict) else {}
    except ValueError:
        return {}


async def judge(test, sample, solvers, scorer, answer):
    text = answer.get("text") or ""
    if test == "code":
        from inspect_evals.bigcodebench.bigcodebench import find_code

        main = "\nif __name__ == '__main__':\n    unittest.main()"
        return {"program": "".join([find_code(text), "\n", sample.metadata["test"], "\n", main])}
    calls = [
        ToolCall(id=str(i), function=c.get("name", ""), arguments=arguments(c.get("arguments")))
        for i, c in enumerate(answer.get("calls") or [])
    ]

    async def answered(state, *a, **kw):
        state.output = ModelOutput.from_content("halos/model", text)
        message = state.output.choices[0].message
        message.tool_calls = calls or None
        state.messages.append(message)
        return state

    state = state_of(sample)
    for solve in solvers:
        state = await solve(state, answered)
    value = (await scorer(state, Target(sample.target))).value
    if isinstance(value, dict):  # IFEval: every instruction of the prompt followed, as published.
        value = value["prompt_level_strict"]
    return {"ok": value == CORRECT or value is True or value == 1}


def pick(samples, count):
    order = list(samples)
    random.Random(SEED).shuffle(order)
    return order[:count] if count else order


async def main():
    p = argparse.ArgumentParser()
    p.add_argument("step", choices=["prepare", "score"])
    p.add_argument("test")
    p.add_argument("--data", type=Path, required=True)
    p.add_argument("--count", type=int, default=0, help="0: all")
    a = p.parse_args()
    samples, solvers, scorer = load(a.test, a.data)
    if a.step == "prepare":
        for sample in pick(samples, a.count):
            print(json.dumps(await question(sample, solvers)))
        return
    by_id = {str(s.id): s for s in samples}
    for line in sys.stdin:
        answer = json.loads(line)
        result = await judge(a.test, by_id[answer["id"]], solvers, scorer, answer)
        print(json.dumps({"id": answer["id"], **result}), flush=True)


if __name__ == "__main__":
    asyncio.run(main())

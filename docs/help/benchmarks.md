# Benchmarks

**Benchmarks** measures the model that runs now, so that you can compare models, engines and settings on your own machine.

## Quality

Well-known tests of how good the answers are:

| Area | Benchmark |
| --- | --- |
| Knowledge | MMLU-Pro |
| Science reasoning | GPQA Diamond |
| Maths | AIME 2026 |
| Following instructions | IFEval |
| Coding | BigCodeBench |
| Using tools | BFCL, the questions with one step |

- A **quick sample** asks part of the questions, the same ones for every model. A **full run** asks all of them and can take days.
- The number after ± is the margin. When two scores are closer than that, the tests can't tell the models apart.
- You can pause and go on later. The tests ask one question at a time, and other people's requests go first. They don't count toward token limits.
- The questions are downloaded from their authors when you first run a test. Code that the model writes runs in a locked container without a network.
- The scores are not the published ones: the sample, settings and engine differ.

## Speed

How fast this machine reads and writes: with a long text, with texts of other lengths, and for several requests at once. Change one thing at a time, such as the performance mode, and test again. Chat and apps are slower while it runs.

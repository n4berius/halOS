# Keeping an eye on it

- **Overview** shows what runs and what needs your attention.
- **Alerts** warn about a drive that is failing or full, heat, a stopped engine or a new update. halOS can also send them to you: see [Alerts on your phone and elsewhere](alerts.md).
- **Jobs** shows downloads.
- **Benchmarks** tests how good and how fast a model is: see [Benchmarks](benchmarks.md).
- **Reporting** has charts of speed, memory, power and temperature, and settings for Prometheus, a monitoring program some people already run.

## What was made

**Reporting**, then **Created**, counts pictures, music, sound effects, speech, written-down recordings and 3D models: how many of each kind, by which model and by whom, the average time, the electricity and its cost, and what didn't work. It counts from the update that added it, and also what apps make with an API key. It never notes what was asked for.

- **Electricity** is an estimate of what the whole machine used while something was made. Whatever else ran then is in it too. For the cost, write your price under **Reporting**, then **Costs**.
- **Tokens:** the programs that make pictures, sounds and 3D models don't count any. So these don't use up anyone's token limit.
- **ComfyUI** makes things on its own, so halOS counts them without time or electricity.
- The chart and the 7 and 30 day views follow days that begin at midnight UTC. **All time** has the chart of the last 30 days.

## What the engine's numbers mean

The Overview shows a few of them under **Engine**, and **Reporting**, then **Engine**, has a chart of each. An engine that doesn't count something has no chart for it.

- **Conversation memory in use** is how full the memory is that all conversations share. People also call it the KV cache. If it stays near 100%, give conversations more memory or make the longest conversation shorter.
- **Wait for the first word** is how long a reply takes to begin. It counts replies that arrive word by word, as in Chat.
- **Prompt text reused** is text the model still remembered, so it did not read it again.
- **Guesses that were right** is for models that guess the next words to write faster.
- **Longest request** is the most tokens one request used. If it is far below your longest conversation setting, you could lower that setting and save memory.
- **Saved conversations** are earlier chats the engine keeps ready. If many are removed to make room, give them more memory or turn on keeping them on the drive, where the engine can.
- **Storage** shows the room on your drives and their health.
- **Self-test** tries chat, power readings, drives, sleep and sound with one button, and says what works. It can also start your other engines one after another with a model you have, and make a picture. Chat and apps wait while it does. Where an engine fails, the result shows what it said, with keys, names and addresses taken out.

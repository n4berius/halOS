# Which machines halOS runs on

halOS is made for machines with an AMD Strix Halo processor (Ryzen AI Max and Max+). This page says which of them it has been tried on. **Do you have one? [Tell us how it went](https://github.com/n4berius/halOS/issues/new?template=hardware.yml)**, also when everything works.

- **Tested**: somebody installed halOS on it and ran a model.
- **Expected to work**: nobody has tried it. It has the same processor, and halOS has the drivers for its network chip, as far as that chip is known.
- **Unknown**: everything else with a Strix Halo processor.

Last checked against makers' pages, reviews and owners' reports on 2026-12-24. A dash means we didn't find it.

| Machine | Status | Memory (GB) | Drive slots (M.2) | Wired network | Good to know |
|---|---|---|---|---|---|
| AMD Ryzen AI Halo | **Tested** (128 GB) | 128, 192 | 1 | 10 Gb | [Review](https://www.storagereview.com/review/amd-ryzen-ai-halo-review-a-dual-os-200b-parameter-desktop-takes-on-the-dgx-spark) |
| Framework Desktop | Expected to work | 32, 64, 128, 192 | 2 | 5 Gb, Realtek RTL8126 | 32 GB is very little for models. [Maker](https://frame.work/desktop?tab=specs) |
| Minisforum MS-S1 MAX | Expected to work | 128, 192 | 2 (one is much slower) | two of 10 Gb, Realtek RTL8127 | Also has a slot for a card. Power modes of 60, 95 and 130 W in its firmware. [Review](https://nascompares.com/review/minsforum-ms-s1-max-review/) |
| GMKtec EVO-X2 | Expected to work | 64, 96, 128 | 2 | 2.5 Gb, Realtek RTL8125 | [Review](https://www.phoronix.com/review/gmktec-evo-x2). See the shared board below. |
| Bosgame M5 | Expected to work | 96, 128 | 2 | 2.5 Gb | See the shared board below. |
| Corsair AI Workstation 300 | Expected to work | 64, 128 | 2 | 2.5 Gb | A button sets about 55, 85 or 120 W. [Review](https://www.tomshardware.com/pc-components/gpus/corsair-ai-workstation-300-review) |
| HP Z2 Mini G1a | Expected to work | 32 to 128 | – | 2.5 Gb | [Maker](https://www.hp.com/us-en/workstations/z2-mini-a.html) |
| Beelink GTR9 Pro | Expected to work, **with a known fault** | 128 | – | two of 10 Gb, Intel E610 or Realtek | Owners report that the Intel network chips stop under heavy load. See below. |
| FEVM, Peladn, NIMO, ACEMAGIC, AOOSTAR, ASRock, GEEKOM and others | Unknown | 64 to 128 | often 2 or 3 | – | |

## Things to set or know

**Graphics memory, in the firmware settings.** Set it to the smallest size there is, often 512 MB. It may be called UMA frame buffer or dedicated graphics memory. What the firmware keeps for graphics is lost to everything else, and Linux lends the graphics chip as much memory as it needs anyway ([AMD's advice](https://rocm.docs.amd.com/en/latest/how-to/system-optimization/strixhalo.html)). halOS warns you when 8 GB or more is kept.

**Beelink GTR9 Pro.** If the network stops under load, update the network chip's firmware from Beelink ([their thread](https://bbs.bee-link.com/d/7762-gtr-9-pro-ethernet-malfunction-under-load)). One owner [turns the Intel ports off in the firmware](https://gist.github.com/diskerror/af7f5507723821f93dccf149139c0943) instead. Do that only if the machine has another network port that works.

**The shared board.** The GMKtec EVO-X2, Bosgame M5, Corsair AI Workstation 300, FEVM FA-EX9, Peladn YO1 and NIMO are [built on the same board](https://github.com/cmetz/ec-su_axb35-linux). Linux needs an extra driver to control its fans and power modes, which halOS doesn't have. So halOS probably shows no performance modes there. Use the machine's button or firmware settings instead. The power it reads from the chip should show as usual.

**Wi-Fi** doesn't work: halOS needs a network cable.

**Several drives.** halOS goes on the drive you choose at the install and leaves the others alone. Add another one for more models on the **Storage** page, which erases it. Each drive stands alone: if one is missing, only its models are.

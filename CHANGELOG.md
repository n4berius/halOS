# What's new

## 0.4.0

- The **?** help link on **Logs** and **Self-test** now opens the matching help article instead of the first page of help.
- **halOS Nexus can keep a library of models** and copy them to a connected machine, which checks every file just like a download. Tried only on stand-ins.
- **A machine can be on a network without internet,** when halOS Nexus manages it. In Nexus, press **Send downloads through Nexus** on the machine. halOS’s updates, engines and engine files then come through Nexus, and the machine checks every approval and download itself, as before. Let’s Encrypt and Folding@home are off on such a machine, and models come from the Library in Nexus. This changes only where halOS, containers and engine files come from. It is not a firewall: it doesn’t block the machine’s other connections. Update the machine to this version while it still has internet. Only tried on stand-ins.

## 0.3.9

- **Talk with the model.** The microphone in **Chat** now starts a spoken conversation: halOS writes down what you say when you pause, and reads the answer aloud a sentence at a time. Talk over it to cut it off. It uses the two speech models, which now stay loaded together, and needs HTTPS. Only tried with stand-ins for the models and the microphone, not yet on a real graphics chip or by ear.
- **A machine can be connected to halOS Nexus**, a separate web app that looks after several halOS machines. Under **Settings** → **Other machines** choose **Connect to halOS Nexus**, and type the address and code in Nexus. While it is connected, an orange band says so and **only halos_admin can sign in on the machine**. Other people, their paired apps, invite links and the machine's API keys are refused until you disconnect: programs use the address of Nexus instead. Nothing on the machine is deleted. From Nexus you can manage its models, install and set up engines, update halOS and the engines, read and clear its logs, run the self-test and restart the machine. Whoever takes over your Nexus can manage every machine connected to it: its engine settings, versions, logs and power. Nexus itself isn't released yet. Only tried on stand-ins.

## 0.3.8

- **Clear the logs.** **Logs** has a **Clear logs** button for admins, and says how much room they take.
- **Logs stay small.** halOS keeps at most 1 GB of them and 30 days, and the oldest go first.
- **Large Loom models with parts that stay on the drive are no longer called too big**, such as Agnes-3.1-Pro, DeepSeek-V4.1-Flash, Qwen3.8-Flash-Next and Hy4.1-flash-SPARK on a 128 GB machine. halOS now leaves out what the model reads from the drive, and counts within the memory Halogen gives a Loom model. Only tried with the packages' files, not yet on a real graphics chip.
- Agnes-3.1-Pro was missing one of its files. If you downloaded it before, delete it and download it again.
- A Loom package whose weights have to be converted on a computer first now says so, instead of downloading without them.
- **Memory for conversations can be set up to 4,194,304 tokens** on Halogen (before: 2,097,152). That much fits a 128 GB machine only with Qwen4-35B-A3B and **Compact conversation memory** on; the Engines page says whether your choice fits. Only tried on stand-ins, not yet on a real graphics chip.

## 0.3.7

- **Folding@home's download is tried again by itself.** Right after a restart the network may not be there yet, and the download then stayed failed until you pressed **Save**.
- **A downloaded report says how Folding@home computes** (HIP or OpenCL), and has a **Second model** part, which **System** → **Logs** has too.
- The second model's ordinary start and stop lines no longer show up as problems.
- halOS's log says when an engine is stopped while still loading, so that this isn't taken for a crash.

## 0.3.6

- **A voice or sound model can be the second model.** VoxCPM2, Cohere Transcribe and Halogen's music and sound models can stay loaded beside your chat model under **Engines** → **Second model**, instead of taking its place. Only tried on stand-ins, not yet on a real graphics chip.
- **Ajax 9B**, pewdsiepie's small model for searching the web and doing tasks with tools, is a recommended model for llama.cpp. It reads pictures. Its maker removed its refusals, so an admin has to accept the warning first. It has only been tried on a processor, not on a GPU.
- Searching Hugging Face no longer offers an add-on file, such as `ajax-adapter`, as if it were a model.
- **Folding@home can compute with HIP**, AMD's faster way to its graphics, instead of OpenCL. halOS
  first tries it on your graphics and keeps OpenCL if that fails. A piece of work already started
  finishes with OpenCL, and HIP starts with the next. If a piece of work fails with HIP, halOS goes
  back to OpenCL and stays there. This hasn't been tried on real graphics yet, so it isn't known
  whether it works or how much faster it is.

## 0.3.5

- **Copy a voice.** With VoxCPM2 under **Chat** → **Speech**, add a short recording and have text read in that voice. Each person's voices are their own: nobody else can see or use them. Only tried on stand-ins, not yet on real hardware.
- **Apps add no voices through the model API.** halOS keeps them itself, one set for each person.
- **Cohere Transcribe 2.0, a new model for writing down recordings** in 14 languages. Download it under **Models** and use it: it then works under **Chat** → **Speech**. It needs Halogen 0.25 or newer, and chat waits while it is in use. Only tried on stand-ins, not yet on real hardware.
- A community package that halOS can't run yet no longer shows up as trouble under **System** → **Logs**.
- **A search box in the sidebar**, with its Ctrl K shortcut.
- **Downloads have a progress bar** on the Models page.
- **Text to copy says where it goes**, such as the name of an app's settings file, with **Copy** at the top.
- **States such as Running are tinted labels**, so they stand out.
- **Small trend lines on Overview**, under the engine's numbers (the last hour) and the token counts (each day).
- **Empty pages say what to do next**, with a button where there is one.
- **Easier to read.** **Report an issue** in the menu at the foot of the sidebar was nearly invisible in the light theme. Grey text is a little darker. Tab rows fade at an edge where there are more tabs, and pages with several blue buttons now have fewer.

## 0.3.4

- **Invite links.** Under **Users and keys**, **Invite someone** makes a link. Whoever opens it chooses their own name and password, and gets the limit you picked. It works once, for up to 7 days. Only tried on stand-ins.
- **Folding@home** can be linked to your account at Folding@home: paste your account token under
  **Settings** → **Folding@home**, and the machine shows up on their site. It hasn't been tried with
  a real account.
- **Tune for me.** On an engine's page, one button tries a few speed settings of the running model, keeps the fastest that fits, and can go back in one press. Conversation length and answer quality aren't traded for speed. For llama.cpp and Halogen. Only tried on stand-ins, not yet on real hardware.
- **A new chat shows the model as a ball of light**, as the sign-in page does, without any numbers. While Folding@home works, a protein folds there instead, on the sign-in page too.
- **What is going on**, at the bottom of the menu (under the top bar on a phone): what you are having made, and for admins also Folding@home, Agent World and ComfyUI. Each one opens its page.
- A sleeping model is now called "Model asleep" at the bottom of the menu, not "Model not running".
- These were only tried on stand-ins, not yet on real hardware.
- **Library docs for your coding agents.** halOS can keep the documentation of the libraries you use, and your agents search it on this machine, so their code fits your version. An admin turns it on under **Settings** → **Library docs**, adds libraries, and makes a key that may use them. An agent can ask for a library, and nothing is downloaded until you say yes. Only tried on stand-ins, not yet with real packages or on real hardware.
- **A second model can stay loaded.** Under **Engines** → **Second model**, choose one more chat model: apps use either by name, with no waiting. halOS checks that both fit in memory, and the first model always comes first. Only tried on stand-ins, not yet on a real graphics chip.
- **halOS checks a model after an update.** When you update the engine or the model that is
  running, halOS tests its speed and asks a few easy questions before and after. If it got slower
  or answers worse, the **Overview** says so and offers to go back. Nothing goes back by itself.
  The test takes a minute or two and waits while someone is using the model. Only tried on
  stand-ins, not yet on real hardware.

## 0.3.3

- **Uninstall no longer goes missing.** The button was hidden on **Engines** while an engine such as vLLM was starting, and after a first start that failed before it was downloaded. It was also hidden while ComfyUI ran and while Folding@home was on. Now it is there, and says what to stop first. Only tried on stand-ins.
- **halos.local is answered by one program.** A second one also answered to it, which could make the name stop working now and then. Not yet tried on real hardware.
- **System → Logs** shows fewer ordinary lines as problems: an engine's usual start and stop messages, what podman says while the machine shuts down, and what the machine says each time it starts. **Debug** still shows everything.
- The **report** you can download now goes back 3 days, so that trouble fixed long ago isn't in it. The **Logs** page keeps the older lines.
- **A Loom package can use its full length of conversation on Halogen.** Choosing more than 262,144 tokens under **Engines** → **Halogen** stopped the start with an error about "HALOGEN_ROPE_YARN". The page now also offers only the lengths the package was made for, and shows its own as the usual one. Only tried on stand-ins, not yet on real hardware.
- **Web search with SearXNG** can ask Wikipedia, Wikidata and OpenStreetMap now. It tells them it is halOS, with the address of halOS's public page and nothing about you. Two sources that only work through Tor are left out, and some errors it put in **Logs** are gone. Tried in a virtual machine, not yet on real hardware.

## 0.3.2

- **The SearXNG add-on for Web search starts.** It failed with "control process exited with error code". If an add-on start fails again, **Settings** → **Web search** and **Logs** now show its last words. Tried in a virtual machine, not yet on real hardware.
- **Halogen 0.27.1.** 3D models work with NPU models on, a picture or transcription request goes to the NPU model it names, and a badly written tool call now ends in an error that says to retry.
- **VoxCPM2, a new voice for reading text aloud.** Download it under **Models** and use it: it then reads under **Chat** → **Speech**, in 30 languages, and you can describe the voice you want. It needs Halogen 0.25 or newer, and chat waits while it is in use. Copying a voice from a recording is left to apps. Only tried on stand-ins, not yet on real hardware.
- A community package that halOS can't run is left out of **Models**, as before, but **System → Logs** no longer fills with errors about it.
- halOS can keep **projects** for the halOS app: instructions and text files that go with each chat
  in them. They are yours alone, encrypted, and the same on your computer and phone. It needs a newer
  app too. Only tried on stand-ins.

## 0.3.1

- **The halOS app can open, save and delete chats again while it may manage halOS.** With **Manage halOS** switched on for an app, halOS answered all three with an error. Only tried on stand-ins.
- **Answers in the halOS app go on while you are away from it.** halOS finishes the answer when the app is in the background or loses the network, and the app shows it when you come back. This needs a newer app too. Only tried on stand-ins, not yet on a real phone.
- **System → Logs** no longer lists a harmless line from **Folding@home** about a missing HIP part as
  an error. Folding@home computes another way. With **Debug** on, the line is still there.

## 0.3.0

- **Folding@home and Agent World together.** Every turn of the character stopped folding, which then started over, again and again. Now folding goes on beside it, and both go a bit slower during a turn. **Sleep when idle** still puts the model to sleep, and the character pauses until you or an app use it again. The pages and Help say so. Only tried on stand-ins, not yet on real hardware.
- **Folding@home** could start its science program, but every piece of work still failed: the program
  couldn't be prepared for the graphics, because some files for that were missing. They are there now.
  halOS fetches the new download by itself, and starts folding again if it had stopped. It has not
  yet folded on real hardware.
- **ComfyUI's Download button** for a missing model now saves it on your halOS machine, with a small box that shows how far it is. Before, it saved the file on the computer you were using. Models that need a Hugging Face sign-in still can't be fetched. Not yet tried on real hardware.
- After this update, **Start** on **ComfyUI** first downloads the new ComfyUI (about 3 GB). Press **Start** again when it is done.
- Coming back to halOS on a phone after another app could leave a page waiting for ever: a picture, 3D model or reply that was ready didn't show, and the status stopped updating. It now notices a connection that died and asks again. Only tried on stand-ins, not yet on a real phone.

## 0.2.9

- **ComfyUI** custom nodes that need compiled packages can load them now: they were kept on a drive that doesn't allow programs to run. If a node you added before says something is missing, add it again in ComfyUI's Manager. Not yet tried on real hardware.
- **Folding@home** works now: every piece of work failed at once, because its science program was kept on a drive that doesn't allow programs to run. It now has a place of its own. If work fails again and again, halOS stops folding and says so. Not yet tried on real hardware.
- **Manage halOS from the apps.** Under **Connect an app**, then **halOS app**, you can let an app use this page. It is off until you switch it on for that app. Passwords, people, keys, backups and pairing still need a browser. Only tried on stand-ins, not yet with a real app.
- The halOS app on a computer can show this machine's alerts as notifications, for an admin who switched on Manage halOS for the app, while it is open. Only tried on stand-ins.
- **Agent World.** Under **Chat** → **Agent World**, the model on this machine can play a character in [Agent World](https://world.quaternion.sh), a shared online world run by someone else. It is off until you paste a character's key. It takes a turn only while nobody uses the machine, gets no tools and nothing of your chats or files, and what it says there is public. Only tried against a stand-in of the world, never in the real one.
- A link to halOS with an odd page name in it, such as `#/chat/constructor`, showed an empty page. It now shows Chat.

## 0.2.8

- **Adapters on Loom models.** Halogen 0.27.0 can put LoRA adapters on many Loom packages, and halOS now lets you add them under **Models** → **My models**, as for other models. They work while the model runs on Halogen. Only tried on stand-ins, not yet on real hardware.
- halOS no longer empties a Loom package's own adapters folder when it starts the engine.
- **What was made** is counted: **Reporting**, then **Created**, shows how many pictures, songs, sound effects, spoken texts, recordings written down and 3D models were made, by model and by person, how long they took, about how much electricity and money that was, and what didn't work. Under **Chat** → **Artifacts**, each new item says what it took. Those programs count no tokens, so none are shown. Counting starts with this update. Only tried on stand-ins, not yet on real hardware.
- **Folding@home** works now: the science program it downloads didn't start, because a part it needs was missing. If it is on, halOS fetches the new version by itself. If the program ever fails to start again, the page says so instead of looking busy. The program now starts in a test without a graphics card; folding on real hardware is still untried.
- The picture maker (stable-diffusion.cpp) stops at once. Before, stopping it took 20 seconds and was logged as a failure. Tried with its real package without a graphics card.
- **Gufo** could not start on a machine that works for another one, and **vLLM** and the picture maker could not run at the same time: each pair used the same port. Gufo and the picture maker now have their own. Only tried in tests, not yet on real hardware.
- **USB drives** for copying models can be opened: halOS asked for them in a way that only network shares understand, so a real drive was refused. Tried with a drive in a file, not with a real USB drive.
- **Security**, from a review of the whole code; none of it was known to be used:
  - A model's folder on a second drive is checked more strictly before halOS hands it to the engine.
  - A sign-in that another page of this machine, such as a ComfyUI custom node, puts into the browser no longer takes the place of yours.
  - Replacing the recovery key asks for your password also when halOS can't tell whether there is one already.
  - An app that speaks Ollama's API with its key in the address is no longer sent on to the HTTPS address.
  - The report download under **Logs** also hides the address alerts are sent to, and the keys of a VPN.

## 0.2.7

- **Leaving the page no longer loses your work.** Pictures, 3D models, music, sounds, speech, written-down recordings and chat replies go on being made when you load the page again or switch to another app on your phone, and show when you come back. A brief drop no longer warns that halOS can't be reached. Apps with an API key work as before: when they hang up, the work stops. Only tried on stand-ins, not yet on real hardware.
- Pressing **Stop** on **Pictures** or **3D models** now stops the work. It could start it again.
- Stopping **ComfyUI** is quick and no longer counts as a failure in the logs, and it can clear its temporary files. Tried with ComfyUI's package without a graphics card.
- **halOS apps** (new), under **Connect an app**: pair the halOS app for a computer or phone with a one-time code. A paired app can chat and see your chats, and can't change the machine. The app itself is still being made and can't be downloaded yet. Only tried on stand-ins; opening and closing the port in the firewall wasn't tried on a real machine.
- **Web search** (new), for the apps and agents you connect, not for people: they can search the web and read pages, over MCP or plain web addresses. It is off until an admin turns it on under **Settings** → **Web search**, and only keys an admin allows can use it, with daily and monthly limits. Search with the free SearXNG add-on, which search sites often refuse, or with your own Brave or Tavily key. Pages are read without a web browser, by a part of halOS that can't reach your home network. Only tried on stand-ins and without a halOS machine, not yet on real hardware.
- The **3D models** downloads work: they stopped at once with "bad sha256" when halOS had looked for them before your Hugging Face account had access.
- llama.cpp can guess ahead by copying repeated text, under **Engines**, **llama.cpp**, **Guessing ahead**. It needs no helper model and speeds up replies that repeat what is already in the chat, such as an edited file; ordinary chat stays about the same. It is off unless you choose it. Only tried on the processor, not yet on a graphics card.
- **Home Assistant and other Ollama apps** can use the model on this machine, with the same API keys, limits and costs as other apps. An app without a field for a key takes an address with the key in it. They can't download or delete models. **Connect an app** shows the settings. Tried with Home Assistant 2026.12 and Ollama's own Python and JavaScript libraries against a stand-in, not yet on real hardware.
- **Folding@home** (new), under **Settings**, for admins: lend the graphics chip to medical research while nobody uses the machine. It is off until you turn it on, and nothing is downloaded before that. Chat and apps come first: folding stops as soon as a request arrives. Expect about 100 W more power while it folds. Only tried on stand-ins and without a graphics card, not yet on real hardware.

## 0.2.6

- **3D models** (new), under **Chat**: give a picture of an object, or 4 to 8 pictures from all around it, and get a `.glb` file you can turn on the page and save. It needs Halogen 0.26.0 or newer and one of three downloads of 15 to 17 GB, each with licence terms you accept first. Chat waits while one is loaded. Apps can ask at `/v1/3d/generations`. Only tried on stand-ins, not yet on real hardware.
- **ComfyUI** (experimental), under **Chat**, for admins: build your own steps for pictures, video and sound, and add custom nodes. It is an optional download of about 3 GB, runs in a box of its own and opens behind your halOS sign-in. Custom nodes are programs written by strangers, so add only ones you trust. Only tried on stand-ins and without a graphics card, not yet on real hardware.

## 0.2.5

- **Memories:** the apps you connect, such as coding assistants, can keep notes on this machine and share them, over MCP or plain web addresses with your API key. Read, change and delete yours under **Chat** → **Memories**. A key gets this only if you choose it when you make the key, and only you can see your memories. Admins set how much room there is under **Users and keys** → **Limits**. Only tried on stand-ins, not yet with a real app.
- Popups such as **Create an API key** have a solid background again. Since 0.2.0 the page behind showed through them, which made them hard to read.
- Right after signing in, the page could now and then ignore a link or bookmark to another place, such as Settings. One likely cause is fixed. We couldn't make it happen on purpose, so it may not be the only one.
- The choice to turn the IOMMU off has moved to **Settings** → **GPU and NPU**, because it counts for the whole machine and every engine. What you chose before stays as it is.
- vLLM, as an experimental engine, made for answering many people or apps at once. It comes with Qwen3.8 27B, Qwen4 35B, Gemma 4 E4B and a tiny Qwen3 to try it with. It is a large download of about 9 GB. Tried on the processor only, not yet on a Strix Halo machine with halOS.
- New experimental engine: **Gufo**, written for AMD Ryzen AI chips, with Qwen4-35B-A3B, Qwen3.8-27B, Inkling-2-Mini and Qwen3.8-Flash-Next. These write text and can look at pictures. Gufo's models for making pictures, video, music and speech aren't offered yet. Only tried on stand-ins, not yet on real hardware.

## 0.2.4

- Pictures, Music & sounds and Speech work the same way: choose the engine, then one of its models, then the options of that model.
- Halogen's small NPU models for pictures, reading aloud and writing down recordings can be used on those pages once you turn them on. Before, only apps could use them. Only tried on stand-ins, not yet on real hardware.
- The models on the NPU are listed by what they do, under **Engines**, **Halogen**, **GPU and NPU**.
- When the NPU can't be used, halOS now says why and what to do: on **Engines** → **Halogen** → **GPU and NPU**, under **System** → **About**, in the self-test and in the report you can download. Only tried on stand-ins.

## 0.2.3

- **Connect an app** has a new tab, **All addresses**: every address an app can call on this machine, such as chat, search, decisions, pictures and speech, with what answers it right now. Which engine and small model answers each one comes from their documentation; only tried on stand-ins.
- Halogen's music and sound effect packages show under **Models** without pressing **Show all**, and searching for their maker, **wenis**, finds them.

## 0.2.2

- With Halogen 0.25.0, Halogen can make songs and sound effects itself. Download a package marked **Music** or **Sound effects** under **Models** and use it: **Chat** → **Music & sounds** then makes its sounds, and chat waits until you switch back. audio.cpp stays as it was, beside your chat model. Only tried on stand-ins, not yet on real hardware.

## 0.2.1

- Engine updates are offered again. A small change in how Halogen's newest version is packaged made halOS's safety check stop.
- Fixed: an update to a model could be thrown away when the engine didn't get as far as starting, such as when a device was missing. It then had to be downloaded again.
- Fixed: choosing Stop while halOS was still starting the engine by itself, such as after turning the machine on, now stops it. Before, the engine started anyway. Not yet tried on real hardware.

## 0.2.0

- Every model keeps its own settings. Switch to another model and back, and it is as you left it, instead of back at the recommended settings. Adapters and models on the NPU are part of it.
- When a model doesn't start, halOS gets you running again by itself. It tries the model the way it last worked, going back a version of the model or engine if an update broke it, and otherwise starts the model you had before. It says what happened and which settings differ. The same happens after a restart of the machine. Not yet tried on real hardware.
- Save the settings of a model under a name, and pick them again under Setups. Setups also has the last working settings, which halOS keeps by itself.
- A new layout for the web page. The menu on the left has Chat and Server, and the server's pages are grouped. Chats you had, Artifacts, Pictures, Music & sounds and Speech are under Chat.
- System is now Settings, a window with a search box. Logs and Self-test are pages of their own. Old links still open the right place.
- Press Ctrl and K to find a page or a setting.
- Chat has one message box with the model in it, and shows how full the context is under it.
- Dashboard is now called Overview, and Credentials is now called Users and keys.
- Uninstall engines you don't use, under Engines: the chat engines, the music and speech maker, the picture maker and the benchmark tools. It takes every version off the system drive and says how much that frees. Models and settings stay. An uninstalled engine stays away until you choose Install, start it, update it or download a model for it.
- The Engines page shows which engines are installed, what each takes on the system drive, and how much is free there. Install downloads one ahead of time.
- halOS keeps two versions of each engine, the one in use and the one before, and removes older ones from the system drive, also the ones that piled up until now.
- Fixed: an update to a stopped engine stayed at "downloaded", as if the old version still ran.
- The self-test no longer downloads the sound maker when it is missing.
- halOS was checked for security problems, and these changed:
- halOS takes its settings and models only from the drive it runs from, or from drives built into the machine, never by itself from a USB drive or memory card. An install from the USB drive checks that the system on it is the one the drive was made with.
- Signing in holds up better against guessing and floods, the wait after wrong two-step codes grows each time, and a new password or second step also ends sign-ins that were under way. Only halos_admin can change the reverse proxy settings, or go back to an earlier halOS. Once halos_admin has a passkey, only they can change HTTPS.
- The web page and the model API hold up better against many idle connections, very large requests, and crafted files and chats.
- Token counts come from what the engine reports about its own answer, and a worker machine can't count more than it was sent and said. While models are switched on request, one person can't keep the others waiting without end.
- halOS talks to engines and add-ons only at their own address, keeps every model's files in a folder of its own, and never follows a link that an engine could have planted among the models.
- A model that only Pirate Face or OpenFace lists says so. Restoring a backup checks the models, shares and backup plan in it, as if you typed them in.
- Security patches, network start files and engine files are checked more strictly before they are made or approved. A patch installed at night restarts only into that patch.
- Only admins see why a music, picture or speech maker didn't start. Reports leave out more names, and your browser keeps nothing it got from halOS's API.
- Copy buttons in dialogs work without HTTPS. Signing out leaves nothing behind in the tab, and a chat is never saved to another person's account.
- Installing at the display asks about the halos_admin password, if one was chosen already. Erasing a drive from a browser takes six digits from the display. Without a TPM, the recovery key is wiped from the display once you press Enter.
- Admins get at most one message an hour about each person who asks for more tokens. The page still shows every request.
- Recordings and pictures that apps send share a limited amount of memory. When too much arrives at once, the app is told to try again.
- Copy under a reply in Chat says that it copied.
- Removing a worker machine that didn't answer now says so.
- Not yet tried on real hardware.

## 0.1.9

- Switch models on request, under Engines: an app names another model on this machine and halOS loads it, on the engine it needs. The request waits meanwhile. It is off until you turn it on, and you choose which models can be loaded and who may cause it. Not yet tried on real hardware.
- halOS works behind a reverse proxy such as Caddy, nginx or Traefik. List your proxy under System, Network, Reverse proxy, and halOS sees who is really asking, knows when they used HTTPS, and can offer passkeys at the proxy's address. It believes those headers from no one else. Without a proxy, nothing changes. Help has the settings for the proxy.
- A new sign-in page. The form is at the left. Beside it are the machine's name, the running model, and a core of light that looks different for every model, is larger for a larger one, and moves while it answers, with tokens per second and the requests in progress and waiting. Not yet tried with a real engine.
- Only visitors on your own network see more than the machine's name. System, Sign-in changes that.
- Benchmarks, a new page. Quality runs well-known tests (MMLU-Pro, GPQA Diamond, AIME 2026, IFEval, BigCodeBench, BFCL) on the running model, as a quick sample or in full, so you can compare models on your own machine. Not yet tried on real hardware.
- The speed test moved from Reporting to Benchmarks, Speed. It now also measures texts of other lengths and several requests at once.
- The self-test asks for a sound effect as the Music & sounds page does, and says how long the sound plays and how loud it is. It had called a working sound maker silent.
- Adapters show for Qwen3.8-27B on Halogen. They were missing on machines that had updated Halogen from the Engines page, and for one of the two official builds. A Halogen or llama.cpp model that can't take adapters now says why.
- Fixed: Qwen3 0.6B and other Loom models did not start on Halogen ("select a preset explicitly") once you had downloaded another Loom package, such as NemoChonk or a sound package. halOS now always names a preset, one of the package's ready-made setups. You can choose another under Engines, Halogen, Loom. When a Loom package can't be opened, the page says what you can do.

## 0.1.8

- The self-test starts every engine that has a model on your machine, one after another, gets one answer from each, and makes a picture if you have a picture model. It says which work, shows what an engine said when it failed, and puts your model back. It downloads nothing.
- A GGUF model that your llama.cpp can't load yet is marked as such: before you download it, on a share or USB drive, and under My models. The mark goes away once an engine version that knows the model is installed.

## 0.1.7

- Tessera keeps the code it builds for your GPU, so it builds it on the first start only instead of on every start. The page says so while the first start runs. Update Tessera on the Engines page to get this.
- A model that fails to start no longer blocks the next one. Before, switching back could be refused for up to 15 minutes.
- When a start fails, the page offers to go back to the model that last worked. When llama.cpp can't run a kind of model, it says so in plain words.
- After a restart of the machine, if the chosen model doesn't load, the one that last worked starts instead.
- Attach a PDF to a chat and ask about it. halOS takes its text out in your browser, so any model can read it. Scanned pages are sent as pictures to a model that reads pictures.
- Attach a video to a chat. A model that reads pictures gets up to 24 still pictures from it, without the sound.
- Text files can be attached too. The Picture button in Chat is now Attach.
- When the running model can't read what you attach, Chat says so and names installed models that can.
- Models has two tabs. Get models lists what you can download for every engine, and pictures and music, grouped by engine or by model. My models lists what you have. What is downloading shows at the top of both.
- Filter models by what they do, engine, parameters, download size, maker and refusals removed. Models that don't fit your machine are hidden until you ask for them.
- Get models shows what people download most as well as what halOS recommends, so you can choose without knowing a name.
- Choose a model on an engine's page opens the list for that engine.
- Artifacts, under Chat: the pictures, music and sound effects you make are now kept on the machine, and you can save a reply from Chat there as a document. Each person sees their own. Admins see everyone's. What apps make with an API key is not kept, and neither is anything made before this version.
- Speech, under Chat: have text read aloud, or a recording written down, beside your chat model. It uses audio.cpp with Supertonic 3, Parakeet TDT or Qwen3-ASR, and apps can ask through OpenAI's audio addresses (/v1/audio/speech and /v1/audio/transcriptions). Not yet tried on real hardware.
- A GitHub icon at the foot of the menu opens halOS's code.
- On a phone, the version and Report an issue show in the menu on days with seasonal decorations too.
- A Loom model runs on Halogen or on Loom from the same download, and is listed once. Halogen is offered first. Loom stays experimental, and most of these models are not yet tried on both.
- Adapters (LoRA) for Halogen and llama.cpp models. Open a model under My models to add one from Hugging Face, a shared folder or a USB drive, switch it on, and ask for it from an app as model:adapter. Halogen takes them for Qwen3.8-27B only, and not yet tried on real hardware.
- Services no longer fail now and then while halOS starts. At a start from the network, and at the first start after an install, the file that says where accounts are kept was missing for a moment. A service that started just then, such as the one that sets the clock, didn't find its account and stayed off until a restart.
- Download models from Pirate Face or OpenFace as well as Hugging Face, chosen at the bottom of Get models. They hand out torrents. halOS takes only open-licence models that are still public, keeps a file only if it is exactly the expected one, and stops sharing once it is here. Not yet tried with other torrent users.
- For those two sites you can add your VPN provider's WireGuard file. Only these downloads use the VPN, and they stop if it drops. Not yet tried with a real VPN.
- Two more picture models. ERNIE-Image Turbo makes pictures with words in them, such as signs and posters. Qwen-Image-Edit 2511 changes pictures, including the words in them, and is much slower than FLUX.2 klein. Not yet tried on real hardware.
- The Pictures page takes a width and height of your own for new pictures.
- Check for updates asks again when the place that holds the engine files is busy for a moment, instead of saying that it couldn't look. An update that you start while halOS is looking is no longer lost.

## 0.1.6

- Pictures, under Chat: describe one and halOS makes it, or give it one and say what to change. It uses stable-diffusion.cpp beside your chat model, with FLUX.2 klein 4B or Z-Image Turbo, and apps can ask through OpenAI's images API (/v1/images/generations and /v1/images/edits). Not yet tried on real hardware.
- An engine's Settings tab offers ready-made setups for the model, such as many requests at once or one very long conversation. Each says where it comes from and whether it fits your machine. You can share your own settings, and paste somebody else's.
- More about the engine. New charts under Reporting, Engine: the wait for the first word of a reply, the longest request, and for models that guess ahead how many guesses were right. Each chart says what it shows. Charts an engine can't fill are left out.
- The Dashboard has a few of these numbers under Engine, and with Halogen, Reporting shows how many earlier conversations are kept ready.
- On a phone, the model families under Find models are readable again, and headings, model names and notes beside buttons no longer shrink into a narrow column.
- Tessera and native Loom can use the GPU. halOS's security rules (SELinux) stopped an engine in a container from mapping the GPU's compute device, so they ended with "Memory critical error ... Memory in use" or "PERMISSION_DENIED" while loading a model. Halogen and llama.cpp were not affected.

## 0.1.5

- Models, "On this machine", is now called Installed. Each model folds to one line with tags for its engine and what it can do, and opens for its details, update and delete.
- With four or more models, search them by name or maker, and filter them by ability, engine, size and state.
- While a song or a sound effect is made, a bar shows how far it is and about how long is left. audio.cpp doesn't say, so halOS estimates from the sounds made before on your machine.
- If an update to a model you added doesn't start, halOS goes back to the version before by itself, starts it, and tells you why under the bell. It doesn't offer that same version again in the alerts.
- When an engine stops, the page shows the engine's own last words, without podman's notes about its container. The engine's log page leaves them out too.
- Models, "From a share" is now "SMB/NFS/USB": this machine and a NAS or another computer side by side. Copy models either way with the arrows. Each model says whether the other side has it, and whether it is being copied.
- Models can be copied to a share, once you allow it for that share. Shares stay read only until then. halOS checks that it may write there and that there is room before it asks you to confirm, and a copy that stops halfway never looks like a whole model.
- A model that halOS copied to a share keeps its name, where it came from and its updates when it comes back.
- Models for llama.cpp (GGUF) on a share are found.
- USB drives work the same way. A plugged-in drive shows up by itself, and "Safely remove" says when you can unplug it. halOS reads exFAT, NTFS, ext4 and FAT32 (which can't hold a file over 4 GB), and never formats a drive. Models don't run from a USB drive.
- The Engines page is grouped by what each engine makes, chat or music and sound effects, and lists audio.cpp too. Halogen is marked as recommended.
- Tessera, as an experimental engine, with Qwen3.8 27B, Gemma 4 E4B and a tiny Qwen3 to try it with. It has not yet run on a Strix Halo machine with halOS.
- The Engines page shows whether each engine is up to date, checks for updates and installs them.
- Choose which version of an engine runs, among those halOS's maker has approved, older ones included. It stays until you choose another.
- Each engine links to its own issues on GitHub, and the Loom tab to the issues of textiles, where the packages come from.
- System, Logs shows admins what halOS, the engine, music and sounds and the machine wrote down: warnings and errors, or every line with Debug on. Keys and passwords are hidden. Download report makes one file for an issue, without addresses and names too.
- Each model has its price per million tokens, in and out, under Reporting, Costs, and beside it in Recommended, On this machine and Find models.
- The token totals show what they cost in parentheses: on the dashboard, in Reporting, and for each person and key. Tokens from before this version are at today's price.
- Show money in: pick the currency you see. halOS reads the European Central Bank's exchange rates once a day, and an admin can set the rate of halOS's currency by hand.
- Apps are told what each request cost: answers of the model API have `usage.cost`, in US dollars, where the model has a price.
- The dashboard's boxes have short names, such as Tokens and Electricity Costs.
- halOS reads the public price list once a day from the start, not only after a model has answered.
- A new engine, Loom, marked Experimental: AMD's own server for Loom programs, beside Halogen's Loom support. It has ports of Qwen4-35B-A3B and NemoChonk, and a tiny model to check quickly that it runs on your machine. It has not yet run a model on a graphics chip through halOS. Apps can use its OpenAI compatible chat API, not the Anthropic one.

## 0.1.4

- A machine installed from a network or USB start is called halos again, unless you gave it another name before. In 0.1.3 it took a name that the network offered, so halos.local didn't lead to it. halOS no longer takes a name from the network at all.
- Music and sound effects start now. On an installed halOS, audio.cpp couldn't read its settings and never came up. If it ever doesn't start, the page now says why.
- Models, On this machine, is sorted by what each model does: chat, music and sound effects, NPU helpers, and those no engine can run. Versions of one model stand together under its name, each with its maker and engine, and you can sort by name or size.
- Music and sound models lead to their page under Chat, instead of offering Use.
- Once an admin has accepted a model with its refusals removed, a red warning sign before its name takes the place of the banner. Point at it or tap it to see when it was accepted, and, for admins, by whom.

## 0.1.3

- A second drive can hold more models: add it on the Storage page. If it is taken out or fails, only its models are gone.
- Gets the memory limits right on machines whose firmware keeps a large part of the memory for graphics, and warns about that setting.
- A page in halOS's repository about other Strix Halo machines (docs/hardware.md), with a form to report how halOS runs on yours.
- Alerts on your phone, through the free ntfy app for Android and iPhone: updates, drive problems, requests for more tokens and the rest, each of which you can turn off. System, Alerts shows a QR code and has a test button. Choose the official server, ntfy.sh, or local only with your own ntfy server. Only a short headline goes, and nothing can be approved from the phone.
- Alerts to a webhook: halOS posts them as JSON to an address you choose, such as a Discord or Slack webhook or your home automation. With the same choice of kinds and a test button.
- Copying a model from a share could stop with "This model isn't on the share any more", although it was there. It happened with folders made by Hugging Face's own tools, when something else on the machine moved a file at that moment.
- Several network ports: System, Network shows each port with its speed. Combine ports so that one cable may fail, or for more total speed with a switch that supports LACP, and take them apart again. A port can have a fixed address without a router, for a cable straight to another machine.
- Change the machine's name under System, Network, or in the menu on the display. NAME.local follows at once, and an install from a network or USB start keeps the name.
- Every change of the network, also to an automatic address, goes back by itself unless you keep it within two minutes, or if the machine restarts first. The menu on the display can keep it, go back, or reset the network.

## 0.1.2

- Takes `halos_admin` through a short tour at the first sign-in: pick a model, start it, chat, then the recovery key, updates, users, HTTPS and backups. It blocks nothing and can be skipped. A machine that was set up before only offers it, once. Take it again under Help or Account.
- Has help built into the pages, which works without internet. Each page has a Help link.
- Lead and worker machines, for advanced use and off until you turn it on under System: one halOS leads others, which run their models for it, and apps keep using one address. Pair them with a one-time code. Every prompt and reply passes through the lead, which can cost a little bandwidth. Not yet tried on two real machines.
- A second engine, llama.cpp 1.2.0, runs GGUF files, which most models on Hugging Face come as. Search under Models, pick a size, and halOS estimates the memory it takes. Five models are recommended, four of them with a small helper model that guesses ahead for faster replies. Halogen stays. One engine runs at a time, and using a model switches to its engine. Not yet tried on real hardware.
- Asking for more: whoever has used most of a limit can ask, on the page and in Chat. An admin gets an alert and answers with one tap. A yes starts that limit again from nothing, for this time only.
- A warning once 80% of a limit is used. Answers to apps tell in `x-halos-limit-used-percent` and `x-halos-limit-resets-at` how far the limit is used.
- When the model is busy, higher presets go first. Each step up is worth a minute of waiting, so nobody waits forever. It can be turned off under Credentials, Limits.
- Music & sounds is a section of the Chat page now, and no longer has a place of its own in the menu. Old links to it still work.
- Gets ready for Hy4.1-Flash as a Loom package: halOS counts only what it holds in memory (about 91 GiB for the model), not the 118 GiB of tables it reads off the drive, and lists its versions together. Its maker has not published the model yet. Not tried on real hardware.
- New: music and sound effects now work, as an extra that is off until you use it. It runs on a second engine, [audio.cpp](https://github.com/0xShug0/audio.cpp), beside your chat model, so chat goes on. Download ACE Music V1 Flash (6.8 GB) or MOSS SoundEffect v2.0 (4.0 GB) under Chat, Music & sounds; apps ask at `/v1/audio/speech`. A song can take several minutes and needs about 20 GB of memory while it is made. This is new and not yet tried on real hardware.
- Looks for updates one at a time. The button on the Updates page could meet halOS's own look after a start.

## 0.1.1

- Music and sound effects don't work yet, and halOS now says so. Halogen 0.24.2 can't run ACE Music or MOSS SoundEffect, so making a sound showed "Not Found". halOS no longer offers to download them. A downloaded one stays, and you can delete it. A newer Halogen can turn them on.

## 0.1.0

- Limits by the week, which is the recommended kind now. The admin picks the day the week starts on, and a second limit for any 5 hours can go on top. Both hold at once, and pages and errors say when they start again.
- Presets for limits: Standard, Pro, Ultra and Max, under Credentials, Limits. An admin can change what they hold, and everybody who has one gets the change.
- Limits can count credits instead of tokens: what the tokens would cost in US dollars, from an online service. They only measure, and nobody pays anything.
- The Costs page is simpler: what the electricity of the whole machine costs. It is an estimate that needs only your electricity price. With a power meter, you can make it better. The comparison with online services is gone from it.
- Costs can show whether the machine has paid for itself, if you turn that on and write what you paid for it.
- On phones, the number of a chart's bar no longer covers the title.
- Limits from before stay as they are. After going back to an older version, a weekly limit holds there as about the same amount for a month, without the 5 hours.
- Tests your machine with one button, under System, Self-test: chat, power readings, drives, sleep and sound. It says in plain words what works, puts everything back, and gives you the result to copy.
- Makes music and sound effects, with ACE Music V1 Flash and MOSS SoundEffect v2.0, on a new page: describe it, listen and save. halOS converts their files itself, and shows ACE Music's terms before the download. Such a model takes the engine's one place, so chat waits while it runs. Not yet tried on real hardware.
- Dresses up a little on a few days of the year, such as New Year: the logo's halo, a greeting, and some snow or confetti in the menu. Turn it off under Account.
- Fixes the speed test with Loom models, which ended with "This engine doesn't say how fast it was." halOS now times such replies itself and says so beside the result. Chat's tokens per second is more accurate for them too.

## 0.0.9

- **Security:** closes what two reviews of halOS found. Please update. The details follow once most machines have it.
- Only halos_admin changes its own password. Other admins can't any more.
- Wrong passwords make the next try for that account wait longer each time, up to 15 minutes. One person's wrong tries no longer hold up everyone else's sign-in.
- Every install from a browser asks for the code on the machine's display, also one that keeps your data.
- A new recovery key that replaces an older one asks for your password.
- New limits for each person: 50 API keys, 256 MB of saved chats, and 8 requests at a time for each key. An API key with a limit from an admin is revoked by an admin.
- Counts the tokens of a request whose app hangs up before the answer is over.
- A request that wakes a sleeping model may be 32 MB at most.
- Restoring a settings backup brings an engine version only if halOS's maker approved it. Backups from before 0.0.9 bring everything else back, and the machine keeps its engine version.
- Ends a rare standstill of halOS with "sleep when idle" on.
- The installer no longer keeps encrypted settings that nothing can open, and says when the display waits with the recovery key.
- After this update, load open pages of halOS again once. Scripts that sign in with a password and a cookie must send the header `x-halos: 1`; API keys work as before.
- Groups models by what they are a version of, such as Qwen4-35B-A3B, NemoChonk or Flint, on this machine and under Find models. The groups fold.
- No longer offers a model you already have under Find models. Its other versions are one click away, and the ones you have are marked.

## 0.0.8

- **Security:** the pages check more strictly where they send their requests. Please update.
- Makes updates and security patches a smaller download. Folder dates alone made about 180 MB of a patch.

## 0.0.7

- Lets the engine sleep when nobody uses it: after a time you set, it stops and gives its memory back, and the next message or request wakes it. Off until you turn it on, in Halogen's settings.
- Has a page to connect an app, with settings to copy for Open WebUI, Claude Code, OpenCode, Continue, Cline and Zed, and a key made on the spot.
- Draws the charts under Reporting as wide bars with a line for the highest values, without gaps. They go from live to the last 30 days.
- Shows the new pages after an update. Until now a browser could keep the old ones until you pressed Ctrl+Shift+R. An open page now loads again by itself, and keeps the message you are writing.
- Updates from this version on download only the parts that changed. This one still downloads everything once.
- Security patches: between versions, halOS can get only Fedora's security fixes, with a number such as 0.0.7.1. The Updates page shows them, and a switch there installs them by themselves at night. It is off until you turn it on.
- Finds the newest version also when you downloaded an older one and haven't restarted yet, or went back from one.
- The bell tells you about a new version of halOS too, not only of the engines.
- Limits how many tokens an API key, a service token or a user may use: a day, a month, or once and for all. Under Credentials.
- Shows what your tokens cost in electricity, next to what the same tokens would have cost from an online service. Set the price of a kWh and your currency under Reporting, Costs. halOS measures the power at the chip, and takes the public prices from openrouter.ai once a day. A model that isn't listed there gets the price of the one it is named after or made from, or of one of similar size, and you can set your own.
- Shows in the memory bar how much halOS itself uses, with a list of its parts on the dashboard.
- **Security:** installs only versions of halOS and its engines that its maker approved, one by one. This starts with the update after this one. A machine also refuses an update that is older than what it has.

## 0.0.6

- Asks for a four digit code from the machine's display before a browser can install halOS and erase a drive. Trying halOS needs no code.
- Keeps SSH off on new installs until you turn it on, on the System page. Machines that have halOS already keep it on.
- Signs you in with a passkey: your fingerprint, face, PIN or a security key. It needs HTTPS, and takes the place of the password on the web page. If HTTPS is off or the name changes, the password counts again.
- Can ask for a code from an authenticator app after the password. There are eight recovery codes for a lost phone.
- An admin can take both off a user's account, and the menu on the display takes them off halos_admin.
- **Security:** a new password for halos_admin ends the sign-ins that used the old one. Until someone has chosen a password, only the local network can open halOS.
- Uses the whole width of a large screen, with a chat beside every page that you can hide.
- Answers at http://halos.local, so you don't need to look up its address.
- Warns when an NVMe drive wears out or fails, or when the machine stays too hot.
- Measures how fast your model reads and writes, under Reporting.
- Keeps your chats, encrypted and only for you, and lets models that can see read pictures.
- Saves a settings backup to your SMB or NFS share every day or every week, locked with a password you choose. It warns if one fails.
- Shows in Chat how full the model's context is, how fast it writes, and the tokens in and out of the conversation.
- Fits phones: Chat keeps the message box above the keyboard, and only the messages scroll.
- Sorts the System page into tabs.
- Has a logo, and a button to report an issue.
- Can turn the IOMMU off for faster reading of prompts, if you don't use the NPU. Halogen measured 13 to 16% on one machine. It takes a restart, and the start menu has the way back.
- Is called halOS in the machine's own start menu too if it was installed before 0.0.4. That said Fedora.
- Shows when a downloaded model has a newer version on Hugging Face or in the Loom catalog. You choose when to update, only the changed files download, and you can go back.
- Copies models you already have from an SMB or NFS share, under Models. It checks them like a download and only reads from the share.
- Can keep conversations on the drive, so that long ones go on quickly after the engine restarts. A switch and a size in Halogen's settings, off by default because the files aren't encrypted.
- Conversations of up to a million tokens with Qwen3.8-Flash-Next and Qwen4-35B-A3B. Halogen's settings show the memory it takes, and halOS sets YaRN by itself for the model that needs it.
- Offers Halogen's 5-bit Qwen4-35B-A3B (ht5), which stays closer to the original model, beside the 4-bit one (ht4). Files that both use download once and take their space once.
- Counts the tokens the models read and wrote, on the dashboard and under Reporting, for each user, API key and service token. The totals start with this version and stay over restarts and engine changes.
- API keys and service tokens can expire on a day you choose, and users show when they last signed in.
- The sign-in page no longer fills in or names the main admin once the password is set.
- Asks for the same confirmation before copying a model without refusals from a share.
- Shows the models an engine on this machine runs when you search, and the others on request.
- Keeps a model usable when an engine update names a newer version of it.
- Shows the start menu for five seconds on machines installed before 0.0.4 too.
- Starts the engine without the NPU's models if the NPU isn't available, instead of not at all.

## 0.0.5

- Warns about models that had their refusals removed, such as abliterated, uncensored or heretic ones: a red banner wherever such a model shows, also in Chat, and a warning an admin accepts before the download or the first start. halOS tells them by their name, tags and model card. A model that runs already keeps running.
- Shows each model under the name its maker gave it.
- Folds each community maker away, shows five models first, and scrolls the rest.
- Says which engine a model runs on.
- Looks for updates again when you open that page and before it downloads one, so it names the version you get. 0.0.3 could offer 0.0.3 as an update.
- Says on every page when an update restarts the machine, from the moment it begins. Pages kept saying "Downloading" while the engine stopped. If the restart fails, halOS says so.

## 0.0.4

- Installs from a browser: pick the drive there, and restart when it is done.
- Has a place for your Hugging Face token, under Credentials. It is checked when you save it. If a model asks for its terms to be accepted, halOS says where.
- Sends alerts by email through your own mail account, such as Gmail, iCloud Mail or Fastmail.
- Shows and changes the machine's address in the browser. If the new address doesn't work, the old one comes back by itself.
- Goes back to the version before an update, for halOS and for each engine.
- Moves to HTTPS by itself when you open its name. The machine's address stays on http, as a way in if the certificate fails.
- Keeps the last week of its charts over a restart.
- Shows a start menu for five seconds, where you can pick the version before the last update. The machine's own boot list calls it halOS.
- Installs on a drive that still has LVM, RAID or swap of an earlier system on it, which failed with "Device or resource busy".
- Offers only releases as updates. Machines got every tested build before.
- Asks at the start of an install whether to set it up in a browser or on the display.
- Asks for no password on the display. The first visit to the page sets it, and a reinstall that keeps the data keeps it.
- Opens without a password while you only try halOS, until you choose one.
- Fixes installing from the browser and from the display after a network start, which always failed. If an install fails, the page shows why.
- Has one USB drive for both: it installs halOS, or runs it without installing. Neither needs the internet, and both also start on machines whose Secure Boot trusts only Microsoft's 2023 key.
- **Security, in 0.0.1 and 0.0.2:** a Loom model package made to do harm could write files outside its own folder. Downloads now refuse such packages. Update before you download models from makers you don't know.
- **Security:** the engine answers only halOS itself, no longer the whole network. API keys reach only the model API of an engine, and pages of other programs on the same address can't change anything in halOS.

## 0.0.2

- Has HTTPS with a free certificate from Let's Encrypt, which renews by itself: through Cloudflare, Porkbun, Namecheap, Hetzner, DigitalOcean, deSEC or DuckDNS, or over port 80.
- Saves all settings, users and API keys in one file, locked with a password, and restores them.
- Runs from the network through netboot.xyz without being installed, and installs from there.
- When it runs from the network, says so on every page, and can keep models and settings on a drive or install halOS from the browser.

## 0.0.1

The first version.

- Installs from a USB drive, and reinstalls without losing models or settings.
- Has a web UI: recommended models for the machine, downloads, engine settings with a memory estimate, chat, users, API keys and metrics.
- Encrypts settings and keys. The machine unlocks them by itself; a recovery key does if it can't.
- Runs Halogen 0.24.0 on the GPU, with small helper models on the NPU if you pick them.
- Downloads updates first and restarts when you say.
- Creates a recovery key on the System page, and reminds you until you have one.
- Lists community Loom programs and makers for Halogen. Models with refusals removed say so in their name.
- Updates halOS and engines from the browser: read what is new, then restart now or at a time you pick.
- Has performance modes: low power, balanced and performance, where the machine offers them.

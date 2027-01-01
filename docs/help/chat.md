# Chat

Write a message and press Enter. Shift and Enter starts a new line. **Stop** ends an answer early. You can load the page again or switch to another app meanwhile: the answer goes on being written, and shows when you come back.

On a wide screen, the chat also stays open beside the other pages.

## Talk with the model

Press the microphone under the message box, then speak. When you pause, halOS writes down what you said, sends it to your chat model, and reads the answer aloud. Both sides stay in the chat as ordinary messages. Talk over an answer, or press **Stop**, to cut it off. **End** brings the message box back.

- **Two small speech models** do the hearing and the reading, beside your chat model. The first time, an admin is offered both to download. More under [Speech](speech.md).
- **HTTPS is needed.** A browser gives its microphone only to a page that came over https, so on `http://halos.local` it can't start. An admin can turn it on under **Settings**, **HTTPS**.
- **Voices.** Choose one of ten under **Voice**. Answers are read in your browser's language, if the voices know it.
- **It is a turn at a time,** with a short wait before each answer. Spoken answers are asked to be short, and without thinking.
- **If it stops itself mid-answer,** the microphone is hearing the speaker. Use headphones, or turn the sound down.
- Music or a sound being made on the machine comes first, and the conversation waits for it.

Live voice is new, and has only been tried with stand-ins for the models and the microphone.

## The picture on a new chat

Above the question, a new chat shows the running model as a ball of light, the same as the sign-in page does. While Folding@home works, a protein folds there.

## What is going on

At the bottom of the menu, halOS lists what goes on beside the chat: what you are having made, and for admins also Folding@home, Agent World and ComfyUI. Choose one to open its page. On a phone the list is under the top bar. Downloads and updates are under **Jobs**.

## Past chats

Your chats are kept encrypted on the machine. Other users don't see them. A reply that you save with **Save to Artifacts** is a document under **Artifacts**, which admins can see. **Past chats** opens or deletes them. **New chat** starts over.

## Long chats

The model can only keep so much of one chat in mind. That is its **context**. The line above the message box shows how full it is. When it is nearly full, start a new chat.

Numbers there are counted in **tokens**. A token is about three quarters of a word.

## Attaching files

**Attach** adds pictures, PDFs, videos and text files to your message. You can also paste a file into the message box.

- **PDFs.** halOS takes the text out in your browser. Any model can read that. Pictures and charts on a page that has text are not seen.
- **Scans.** A page without text is sent as a picture, up to 20 pages a file. That needs a model that reads pictures.
- **Videos.** The model gets still pictures, one for each second and at most 24, spread over the whole video. It does not hear the sound, and it can miss what happens between two pictures. This needs a model that reads pictures. Use MP4 (H.264) or WebM if your browser can't play the file.
- **Long files.** A file has to fit in the model's context. From a PDF that doesn't, the first pages are sent, and halOS says how many.

A file stays part of the chat, so the model reads it again for every question. Start a new chat when you are done with it.

## Pictures

Some models read pictures. If yours doesn't yet, an admin can turn on **Read images** in the engine's settings, where the engine has that setting.

## If the model is asleep

It wakes on your next message. The answer takes longer then.

## Wrong answers

A model can be wrong and still sound sure. Check what matters.

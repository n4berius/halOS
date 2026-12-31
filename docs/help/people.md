# People and limits

Open **Users and keys**.

## Users

**Add a user** gives someone their own sign-in. An **admin** manages the machine. A **user** can chat, make their own API keys and see their own use. They can't see other people's chats.

`halos_admin` is the main admin. It can't be removed.

## Invite links

**Invite someone** makes a link to send to a person, such as in a message. They open it, choose their own name and password, and are a **user**, never an admin. You choose their limit when you make the link.

A link works once, for 1, 3 or 7 days. halOS shows it only when you make it, and anyone who has it can use it. **Cancel** stops one that wasn't used. Links you made also stop when you change your password, or stop being an admin.

The link starts with the address you opened halOS at. An address such as `halos.local` or `192.168.1.20` only works on your home network. For someone elsewhere, open halOS at an address they can reach, then make the link there.

## Limits

You can limit how much a person or a key may use. By the week is the recommended kind, and you pick the day the week starts on. A second limit for any 5 hours can go on top. Daily, monthly and once-and-for-all limits work too.

**Presets** (Standard, Pro, Ultra and Max) under **Limits** save typing. Change what one holds, and everybody who has it gets the change.

A limit counts **tokens** or **credits**. A token is about three quarters of a word, and input and output count together. Credits are what the tokens cost in US dollars at each model’s price per million tokens. They only measure, and nobody pays anything.

At 80% of a limit, halOS warns. Whoever has used most of a limit can ask for more, on the page or in Chat. An admin gets an alert and answers with one tap. A yes starts that limit again from nothing, that time only.

When the model is busy, higher presets go first. Nobody waits forever: each step up is worth a minute of waiting. You can turn this off under **Limits**.

## Service tokens

A service token is for a proxy, such as LiteLLM, that already manages its own users. halOS counts all its use together.

## What it costs

**Reporting**, **Costs** shows two things. **Electricity** is an estimate for the whole machine, and needs only your electricity price. **What each model costs** is a price per million tokens, in and out. halOS takes public prices once a day, and you can set your own. Each request is counted at the price then, and the token totals show it in parentheses. Tokens from before halOS kept count of this are at the price of the day it began. Nobody pays these amounts.

You can also turn on whether the machine has paid for itself.

**Show money in** changes the currency you see. Exchange rates come from the European Central Bank once a day; an admin can write one by hand under **Change the price**.

Apps get each request's cost too: the answer of the model API has `usage.cost`, in US dollars.

## Memories

Each person also has room for [memories](memories.md), which their apps keep. Set how much under **Limits**.

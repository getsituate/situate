---
title: "What I Gave Up When I Stopped Copying and Pasting"
author: marcus-held
date: 2027-01-02
description: "When I pasted an email into my AI assistant, I could leave out the rest of the thread. What happens when the assistant fetches the email itself?"
cover: email-clipping.jpg
coverAlt: "Purple scissors cut the latest message from a long email thread."
---

A few days ago, I wrote that I wanted to be able to stop using Claude. Suppose I’d done just that. After reading about [Anthropic’s experiment with device data](https://support.claude.com/en/articles/19289096-removing-a-fraud-prevention-test-from-claude), I could have switched to ChatGPT, turned off analytics and model training, opened a local Git project in the desktop app and typed “hi.”

I wonder how much of my source code I’d have sent to OpenAI.

In [a test by Clark Holton at Mooth](https://mooth.ai/blog/chatgpt-desktop-privacy-switch-bypass), that greeting was enough for the Mac app to send changes from three local test files to an OpenAI analytics server. The coding agent hadn’t touched any of them. [OpenAI says](https://the-decoder.com/openais-desktop-app-kept-sending-local-code-to-its-servers-despite-privacy-opt-outs/) a bug caused the app to ignore the analytics setting. The company disabled the feature and says it honored the training opt-out.

Meanwhile, [Anthropic disclosed](https://support.claude.com/en/articles/19350237-chat-titles-and-location-data-erroneously-shared-with-our-fraud-prevention-provider) that from June 2024 to December 2026, Claude on the web and desktop had been sending chat titles to Sift, a company it uses to detect fraud. No full conversations, Anthropic says. If you have Claude open, take a look at the titles in your sidebar and see how much of a comfort that is.

I still want to be able to switch providers. But in both cases I could have kept the provider and avoided the particular problem by using a different app. Anthropic says it didn’t share chat titles from Claude Code in the terminal. Holton found that the standalone Codex command-line tool was unaffected by the upload he documented.

So what about the app I use every day? How much do I trust the person who wrote it?

In my case, that’s a slightly awkward question. I wrote it.

## How my coding agent got access to my inbox

Someone on Hacker News recently asked [what tools people were using to avoid AI lock-in](https://news.ycombinator.com/item?id=51147014). The funny thing about [the setup I described in my reply](https://news.ycombinator.com/item?id=51158965) is how much of it came from wanting to use fewer tools.

About a year ago, I switched from Claude Code to OpenCode for programming. I kept my personal notes in Obsidian. As far as OpenCode was concerned, my Obsidian folder was just another directory full of Markdown files. Why learn a different tool to work with those?

So I started running OpenCode in that folder, too. Later I switched to Pi, another coding agent.

I’d get an email I wanted help replying to. Some of the information I needed was in my notes, which Pi could already search. The email itself was in my inbox, so I’d copy it and paste it into Pi.

After doing that often enough, it occurred to me that I could just write a Pi plugin to fetch the email. Much the same thing happened with my calendar.

By then I had a pretty good personal assistant. I liked working this way enough that I turned it into an open source project called [Situate](https://github.com/getsituate/situate).

It’s only when I try to explain why you might want to give an app I wrote access to your inbox that I find myself appreciating a feature of copy and paste.

I got to decide where to stop selecting text.

Say I wanted help answering the last question in a long email thread. I could copy just that question and leave out the entire exchange quoted below it. I didn’t have to explain to Pi that I wanted it to ignore the rest of the thread. As far as Pi was concerned, it wasn’t there.

I’d happily give up the copying and pasting again. I’d just like to know what took its place.

## You can ask Claude to check my work

If you use Situate with a cloud model to draft a reply, [your AI provider may receive the original email and details from its attachments](https://getsituate.com/principles.html#data-access). And if you tell a plugin to look at just one email, that instruction doesn’t limit what the plugin has permission to read.

I can tell you all this on the website. You still have to take my word for it unless you have some way of checking.

As a developer, I can go looking for the code that fetches the email and follow it all the way to the request the app sends to the model. I doubt many people want to spend their afternoon doing that just to get a little help with their correspondence.

But tracing a request through unfamiliar code is exactly the sort of thing you can ask a coding assistant to do. You don’t even have to install Situate to try it. Give a coding assistant that can read GitHub repositories [the link to our source code](https://github.com/getsituate/situate) and try the example from our [Principles page](https://getsituate.com/principles.html#open-development):

> When I ask Situate to find deadlines in my notes, what can it send to my AI provider? Show me the relevant code and explain it in plain English.

I’d keep the second sentence. If the answer is that Situate only sends the lines containing deadlines, I’d like to see where in the code it cuts out the rest of the note.

An assistant can miss things. Even a careful reading of the source tells you what that version of the app _can_ send, not what left your computer in a particular chat or what the provider did with it afterward.

Still, there’s something I rather like about asking Claude to check whether I’m keeping my promises about Situate. For that conversation, the only thing you need to share with Claude is my code.

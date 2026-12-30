---
title: Build for a shop
description: What you can build for a shop on the platform, and which chapter to open.
---

A program works with a shop of this platform through the **API**. It hears about changes through **webhooks**.

| You want to | Open |
|---|---|
| read or change products, stock and orders from your program | [First request](/api/) |
| hear about a new order at once | [Receive a webhook](/webhooks/) |

Each takes about ten minutes. For what a request takes and answers, open **Reference** in the menu.

## What you need

- A person in the shop who is an owner or an admin. Only they can create keys and webhooks.
- For the API: any language that can send an HTTPS request. The samples use `curl`.

## What a program cannot do

A key never opens payments, refunds, staff, shop settings, domains, billing or the publishing of a theme. A person does those in the admin.

## Give these docs to your AI

[`/llms.txt`](/llms.txt) lists every page with one sentence about it. Each page has a link **This page as Markdown** under its title.

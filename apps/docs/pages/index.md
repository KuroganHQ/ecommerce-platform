---
title: Build for a shop
description: What you can build for a shop on the platform, and which chapter to open.
---

A shop on this platform has two doors for developers. Programs come in through the **API** and hear about changes through **webhooks**. The look of the shop is a **theme**: source code that you can change.

| You want to | Open |
|---|---|
| read or change products, stock and orders from your program | [First request](/api/) |
| hear about a new order at once | [Receive a webhook](/webhooks/) |
| know exactly what a request takes and answers | the Reference in the menu |

## What you need

- A shop, and a person in it who is an owner or an admin. Only they can create keys and webhooks.
- For the API: any language that can send an HTTPS request. The samples use `curl`.

## What a program cannot do

A key never opens payments, refunds, staff, shop settings, domains, billing or the publishing of a theme. A person does those in the admin.

## Give these docs to your AI

[`/llms.txt`](/llms.txt) lists every page with one sentence about it. Each page has a link **This page as Markdown** under its title.

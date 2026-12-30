---
title: Build for a shop
description: What you can build for a shop on the platform, and which chapter to open.
---

A program works with a shop of this platform through the **API**. It hears about changes through **webhooks**.

| You want to | Open |
|---|---|
| read or change products, stock and orders from your program | [First request](/api/) |
| hear about a new order at once | [Receive a webhook](/webhooks/) |
| offer your service to many shops | [Publish an app](/apps/) |

Each takes about ten minutes. For what a request takes and answers, open **Reference** in the menu.

## What you need

- A person in the shop who is an owner or an admin. Only they can create keys and webhooks.
- For the API: any language that can send an HTTPS request. The samples use `curl`, and a few use `jq` to read an answer.

## What a program cannot do

A key cannot send money back, change the staff, the payment methods, the domains or the billing, or publish a theme. A person does those in the admin.

## Give these docs to your AI

[`/llms.txt`](/llms.txt) lists every page with one sentence about it. Each page has a link **This page as Markdown** under its title.

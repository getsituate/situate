---
name: website-geo
description: Assess Situate’s visibility and citations in ChatGPT and other AI answers (GEO), or check crawler access for model training.
---

# Separate model training from AI search

For training questions, check whether the provider’s training crawler can reach the intended public URL. Check the live `/robots.txt` and firewall policy. With authorized log access, verify crawler identity against provider guidance. Report permission and observed fetches separately. Neither a crawl, a citation nor an answer without web search proves that a provider used the page to train a model.

## Which service needs access?

Check the target host, response headers and page directives. [Local previews](../../../../website/README.md#checks-and-static-output) deliberately send `noindex, nofollow`. Recheck provider guidance before recommending changes. Don’t broaden training permissions to improve search visibility.

- [OpenAI](https://developers.openai.com/api/docs/bots): Check `OAI-SearchBot` and its published IP ranges for ChatGPT search. Search can stay open while `GPTBot` is blocked from crawling for training. `ChatGPT-User` handles user requests and may bypass robots rules. A successful fetch or a navigational link doesn’t establish search eligibility.
- [Google AI Overviews and AI Mode](https://developers.google.com/search/docs/appearance/ai-features) require indexing and snippet eligibility. Check Googlebot access, preview restrictions and the [Search generative AI control](https://developers.google.com/search/docs/fundamentals/gen-ai-controls) in Search Console. `Google-Extended` covers certain training and non-Search grounding uses, not inclusion in Search.
- [Anthropic](https://support.claude.com/en/articles/8896518-does-anthropic-crawl-data-from-the-web-and-how-can-site-owners-block-the-crawler) honors separate robots rules for search indexing (`Claude-SearchBot`), user requests (`Claude-User`) and potential training (`ClaudeBot`).
- [Perplexity](https://docs.perplexity.ai/docs/resources/perplexity-crawlers) uses `PerplexityBot` for search. `Perplexity-User` generally ignores robots rules for user requests. Neither collects foundation model training data.

## Can the cited passage support the answer?

Give readers [firsthand evidence](https://developers.google.com/search/docs/fundamentals/ai-optimization-guide) they can check. For a product capability, link to a worked guide and state prerequisites in text, not just in a screenshot.

Keep qualifications beside the claim. For “Does Situate include free AI usage?”, the [homepage FAQ](../../../../website/messages.en.json) (`faq.three.a`) distinguishes the free app from possible provider charges. Check the [published wording](https://getsituate.com/) against [positioning](../../../../docs/positioning.md). If an answer drops the caveat, inspect the cited page before rewriting the FAQ.

For authorized trials, repeat the same question before and after a change. Record date, service, search mode and exact prompt. Omit URLs for discovery and the brand name for recommendations. Supplying a URL tests retrieval, not discovery.

Report separate counts for mentions, accurate answers and supporting citations, with the sample size. Open the citation: [ChatGPT’s sources list](https://help.openai.com/en/articles/9237897-chatgpt-search) also includes uncited links. Referral visits measure traffic, not citations.
